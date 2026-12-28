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
use rusqlite::{OptionalExtension, TransactionBehavior};
use tracing::{error, warn};

use crate::backup;
use crate::sched::Runner;
use crate::store::rules::Now;
use crate::store::{Error, reads};

#[cfg(test)]
mod plans;

const DAY: u64 = 86_400;
const WEEK: u64 = 7 * DAY;
const STRICT_TEXT: u64 = 12 * 3_600;

struct JobRow {
    id: String,
    state: String,
    revision: i64,
    current_attempt: i64,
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
    let mut next_sweep = Instant::now()
        .checked_add(times.sweep_every)
        .unwrap_or_else(Instant::now);
    let mut checkpoint_due = false;
    while !run.stopping() {
        if paused(&run) {
            crate::sys::sleep(Duration::from_millis(200));
            continue;
        }
        let now = Instant::now();
        if now >= next_backup {
            let degrades = run.degrades();
            if run.backup_allowed()
                && let Err(e) = backup::check(run.db_path(), run.backups_dir(), || {
                    run.backup_allowed() && run.degrades() == degrades
                })
            {
                error!("the daily backup failed, the next check tries again: {e}");
            }
            next_backup = Instant::now()
                .checked_add(times.backup_check)
                .unwrap_or_else(Instant::now);
        }
        if now >= next_sweep {
            sweep(&run);
            if prune(&run) {
                checkpoint_due = true;
            }
            if checkpoint_due && !run.stopping() && !run.degraded() {
                match checkpoint(&run) {
                    Ok(true) => checkpoint_due = false,
                    Ok(false) => {
                        warn!("the truncating checkpoint is busy; the next sweep tries again")
                    }
                    Err(e) => warn!(
                        "the checkpoint after pruning failed; the next sweep tries again: {e}"
                    ),
                }
            }
            next_sweep = Instant::now()
                .checked_add(times.sweep_every)
                .unwrap_or_else(Instant::now);
        }
        let wake = next_backup.min(next_sweep);
        let wait = wake
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(200));
        if !wait.is_zero() {
            crate::sys::sleep(wait);
        }
    }
}

/// 9.4: no sweep, prune or copy while a restored file waits for its first snapshot.
fn paused(run: &Runner) -> bool {
    match run.with_maintenance(|conn| reads::restore_pending(conn)) {
        Ok(pending) => pending,
        Err(Error::Refused("stopping") | Error::Degraded(_)) => true,
        Err(e) => {
            warn!("the restore gate cannot be read: {e}");
            true
        }
    }
}

/// 9.4: delete news older than a day and jobs ended over a week ago, told, that no
/// `retry_of` names; children first; advance `gap_seq` to the greatest removed sequence
/// in each transaction. At most 1,000 news and 200 jobs in one transaction; stop when
/// stopping or degraded. True when something was deleted (so the WAL is truncated).
const NEWS_BATCH: i64 = 1_000;
const JOB_BATCH: i64 = 200;

fn prune_batches(run: &Runner) -> (bool, usize) {
    let now = Now::take().0;
    let news_cutoff = Now(now.saturating_sub(DAY)).text();
    let job_cutoff = Now(now.saturating_sub(WEEK)).text();
    let mut deleted = false;
    let mut batches = 0usize;
    loop {
        if run.stopping() || run.degraded() {
            break;
        }
        let answer = run.with_maintenance(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut top = 0i64;
            let mut any = false;
            let mut news_top: Option<i64> = None;
            {
                let mut stmt = tx.prepare(
                    "DELETE FROM news WHERE seq IN
                     (SELECT seq FROM news WHERE at <= ?1 LIMIT ?2) RETURNING seq",
                )?;
                let mut rows = stmt.query(rusqlite::params![&news_cutoff, NEWS_BATCH])?;
                while let Some(row) = rows.next()? {
                    let seq: i64 = row.get(0)?;
                    news_top = Some(news_top.map_or(seq, |t: i64| t.max(seq)));
                }
            }
            if let Some(t) = news_top {
                top = top.max(t);
                any = true;
            }
            let ids: Vec<String> = {
                let sql = "SELECT j.id FROM jobs j
                    WHERE j.state IN ('succeeded','failed','cancelled','declined','unanswered',
                        'expired','replaced','unknown')
                    AND j.ended_at IS NOT NULL AND j.ended_at <= ?1
                    AND j.told_at IS NOT NULL
                    AND NOT EXISTS (SELECT 1 FROM jobs r WHERE r.retry_of = j.id)
                    ORDER BY j.id LIMIT ?2";
                let mut stmt = tx.prepare(sql)?;
                let rows =
                    stmt.query_map(rusqlite::params![&job_cutoff, JOB_BATCH], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for id in &ids {
                let job_top: Option<i64> =
                    tx.query_row("SELECT max(seq) FROM news WHERE job = ?1", [id], |r| {
                        r.get(0)
                    })?;
                if let Some(t) = job_top {
                    top = top.max(t);
                }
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
                any = true;
            }
            if top > 0 {
                let prior: Option<String> = tx
                    .query_row("SELECT value FROM meta WHERE key = 'gap_seq'", [], |r| {
                        r.get(0)
                    })
                    .optional()?;
                let prior = match prior {
                    Some(text) => text.parse::<i64>().map_err(|error| {
                        Error::Corrupt(format!("meta.gap_seq is no number: {error}"))
                    })?,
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
            Ok(any)
        });
        match answer {
            Ok(true) => {
                deleted = true;
                batches = batches.saturating_add(1);
                if batches.is_multiple_of(10)
                    && !run.stopping()
                    && !run.degraded()
                    && let Err(error) = passive_checkpoint(run)
                {
                    warn!("the passive checkpoint failed: {error}");
                }
                crate::sys::sleep(Duration::from_millis(1));
            }
            Ok(false) => break,
            Err(Error::Refused("stopping") | Error::Degraded(_)) => break,
            Err(e) => {
                error!("pruning failed, the next sweep tries again: {e}");
                break;
            }
        }
    }
    if deleted {
        run.tell();
    }
    (deleted, batches)
}

fn prune(run: &Runner) -> bool {
    prune_batches(run).0
}

/// A passive checkpoint on a separate connection between prune batches: keeps the WAL
/// from reaching the auto-checkpoint threshold inside a batch commit, never holding the
/// writer lock and never waiting.
fn passive_checkpoint(run: &Runner) -> Result<bool, String> {
    let db_path = run.db_path();
    if !fs::symlink_metadata(db_path).is_ok_and(|m| m.is_file()) {
        return Err("database path is not a regular file".into());
    }
    let conn = crate::db::connect_default(db_path).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::ZERO)
        .map_err(|e| e.to_string())?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA secure_delete = ON;")
        .map_err(|e| e.to_string())?;
    let (busy, _, _): (i64, i64, i64) = conn
        .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| e.to_string())?;
    Ok(busy == 0)
}

/// The one truncating checkpoint after a prune. Never on a degraded or stopping database
/// and never on a link; a separate connection with no wait: a busy answer leaves the
/// obligation for the next sweep and never degrades the service.
fn checkpoint(run: &Runner) -> Result<bool, String> {
    let degrades = run.degrades();
    if run.stopping() || run.degraded() {
        return Err("the database is stopping or degraded".into());
    }
    let db_path = run.db_path();
    if !fs::symlink_metadata(db_path).is_ok_and(|m| m.is_file()) {
        return Err("database path is not a regular file".into());
    }
    let conn = crate::db::connect_default(db_path).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::ZERO)
        .map_err(|e| e.to_string())?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA secure_delete = ON;")
        .map_err(|e| e.to_string())?;
    if run.stopping() || run.degraded() || run.degrades() != degrades {
        return Err("the database became degraded or stopping".into());
    }
    let (_, _, _): (i64, i64, i64) = conn
        .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| e.to_string())?;
    if run.stopping() || run.degraded() || run.degrades() != degrades {
        return Err("the database became degraded or stopping".into());
    }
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
    let stamp = backup::parse_stamp(rest.get(..15)?)?;
    let tail = rest.get(15..)?.strip_prefix('-')?;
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
                 WHERE id = ?1 AND result_state = 'strict' AND told_at IS NULL",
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
pub(crate) fn sweep(run: &Runner) {
    let now = Now::take().0;
    let read = run.with_maintenance(|conn| {
        let jobs: Vec<JobRow> = {
            let sql = "SELECT id, state, revision, current_attempt, strict, ended_at, told_at, result_state FROM jobs";
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(JobRow {
                    id: r.get(0)?,
                    state: r.get(1)?,
                    revision: r.get(2)?,
                    current_attempt: r.get(3)?,
                    strict: r.get::<_, i64>(4)? != 0,
                    ended_at: r.get(5)?,
                    told_at: r.get(6)?,
                    result_state: r.get(7)?,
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
    let named_attempts: HashSet<(String, i64)> =
        attempts.iter().map(|a| (a.job.clone(), a.n)).collect();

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
    let live: HashMap<&str, (i64, i64)> = jobs
        .iter()
        .filter(|j| !ended.contains(j.id.as_str()))
        .map(|j| (j.id.as_str(), (j.revision, j.current_attempt)))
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
            let Some(&(revision, current_attempt)) = live.get(name.as_str()) else {
                if let Err(e) = remove_tree(&path) {
                    warn!("{name}: the orphan work folder stays: {e}");
                }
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
                    rest.parse::<i64>().ok().is_some_and(|n| {
                        old_attempts.contains(&(name.clone(), n))
                            || (n <= current_attempt
                                && !named_attempts.contains(&(name.clone(), n)))
                    })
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
            "aside-20260101-1가나다-0",
        ] {
            assert_eq!(aside_stamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn removing_a_tree_does_not_follow_a_link() {
        let folder = crate::helpers::test_folder("keep-link");
        let target = folder.join("target");
        fs::create_dir(&target).unwrap();
        crate::sys::write_file(target.join("keep"), "made up").unwrap();
        let tree = folder.join("tree");
        fs::create_dir_all(tree.join("inside")).unwrap();
        std::os::unix::fs::symlink(&target, tree.join("link")).unwrap();
        remove_tree(&tree).unwrap();
        assert!(fs::symlink_metadata(&tree).is_err());
        assert_eq!(fs::read_to_string(target.join("keep")).unwrap(), "made up");
    }

    #[test]
    fn prune_runs_in_bounded_batches_with_indexes() {
        let (run, _home) = crate::sched::test_runner("keep-prune");
        run.with(|conn| {
            conn.execute_batch(
                "INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
                 VALUES ('q-live',1,1,'podcast',0,'{}','T','d','m','[]','queued',1,1,'2020-01-01T00:00:00Z',0,0,'ordinary');
                 WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x<500)
                 INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,ended_at,told_at,never_ran,current_attempt,result_state)
                 SELECT 'q-old-'||x, 1000+x, 1000+x, 'podcast', 0, '{}', 'T', 'd', 'm', '[]', 'succeeded', 1, 1, '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z', 0, 0, 'ordinary' FROM c;
                 WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x<2500)
                 INSERT INTO news (job,state,at,applied) SELECT 'q-live','queued','2020-01-01T00:00:00Z','[]' FROM c;",
            )?;
            Ok(())
        })
        .unwrap();
        let (deleted, batches) = prune_batches(&run);
        assert!(deleted);
        assert!(batches >= 3, "prune ran in {batches} batches");
        let (news, old, live, gap, indexes) = run
            .with(|conn| {
                let news: i64 = conn.query_row("SELECT count(*) FROM news", [], |r| r.get(0))?;
                let old: i64 = conn.query_row("SELECT count(*) FROM jobs WHERE id LIKE 'q-old-%'", [], |r| r.get(0))?;
                let live: i64 = conn.query_row("SELECT count(*) FROM jobs WHERE id='q-live'", [], |r| r.get(0))?;
                let gap: i64 = conn.query_row("SELECT CAST(value AS INTEGER) FROM meta WHERE key='gap_seq'", [], |r| r.get(0))?;
                let indexes: i64 = conn.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='index' AND name IN ('news_at','news_job','order_keys_job','slots_job')",
                    [], |r| r.get(0))?;
                Ok((news, old, live, gap, indexes))
            })
            .unwrap();
        assert_eq!((news, old, live), (0, 0, 1));
        assert_eq!(gap, 2500);
        assert_eq!(indexes, 4);
    }

    #[test]
    fn sweep_removes_unnamed_live_attempts_and_orphan_folders() {
        let (run, home) = crate::sched::test_runner("keep-sweep");
        let job = crate::sched::test_job(&run, "sweep", 0);
        run.with(|conn| {
            conn.execute(
                "INSERT INTO attempts (job,n,kind,unit,boot_id,revision,dispatched_at,outcome) VALUES
                 (?1,1,'work','u','b',2,'2020-01-01T00:00:00Z',NULL),
                 (?1,4,'work','u','b',1,'2020-01-01T00:00:00Z','success')",
                [&job],
            )?;
            conn.execute("UPDATE jobs SET revision=2, current_attempt=2 WHERE id=?1", [&job])?;
            Ok(())
        })
        .unwrap();
        let work = home.join("work").join(&job);
        for n in 1..=4 {
            fs::create_dir_all(work.join(format!("a{n}"))).unwrap();
        }
        let orphan = home.join("work/q-orphan/a1");
        fs::create_dir_all(&orphan).unwrap();
        sweep(&run);
        assert!(work.join("a1").is_dir(), "a named attempt stays");
        assert!(
            !work.join("a2").exists(),
            "an unnamed attempt at or below the high-water goes"
        );
        assert!(
            work.join("a3").is_dir(),
            "an attempt above the high-water stays"
        );
        assert!(!work.join("a4").exists(), "an old revision attempt goes");
        assert!(
            !home.join("work/q-orphan").exists(),
            "an orphan job folder goes"
        );
    }

    #[test]
    fn checkpoint_never_touches_a_degraded_or_stopped_database() {
        let (run, home) = crate::sched::test_runner("keep-checkpoint");
        let _job = crate::sched::test_job(&run, "cp", 0);
        let wal = home.join("queue.db-wal");
        let before = fs::read(&wal).unwrap();
        assert!(!before.is_empty());
        run.with(|_| Err::<(), _>(Error::DiskFull)).unwrap_err();
        assert!(run.degraded());
        assert!(checkpoint(&run).is_err());
        assert_eq!(fs::read(&wal).unwrap(), before);

        let (run2, home2) = crate::sched::test_runner("keep-checkpoint-stop");
        let _job = crate::sched::test_job(&run2, "cp", 0);
        let wal2 = home2.join("queue.db-wal");
        let before2 = fs::read(&wal2).unwrap();
        run2.close();
        assert!(checkpoint(&run2).is_err());
        assert_eq!(fs::read(&wal2).unwrap(), before2);
    }

    #[test]
    fn upkeep_is_paused_while_restore_reconciliation_stands() {
        let (run, _home) = crate::sched::test_runner("keep-paused");
        assert!(!paused(&run));
        run.with(|conn| {
            conn.execute_batch("INSERT INTO meta VALUES ('restore_pending', '1');")?;
            Ok(())
        })
        .unwrap();
        assert!(paused(&run));
        run.with(|conn| {
            conn.execute_batch("DELETE FROM meta WHERE key = 'restore_pending';")?;
            Ok(())
        })
        .unwrap();
        assert!(!paused(&run));
    }
}
