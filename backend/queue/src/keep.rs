//! Pruning and the sweep (design 9.4, 10): news goes after 24 hours, a told job no other
//! `retry_of` names after 7 days, with its children and the gap in one transaction; the
//! sweep removes ended work, lower revisions, expired asides, declined payloads and due
//! strict text, following no link, and gives the owner back the right to write where a job
//! took it. A busy truncating checkpoint is retried next sweep.
//! The maintenance thread checks the daily copy on the first pass and hourly, runs the sweep
//! on the first pass and every interval after that, and right after a commit applies its
//! rules to the folders of the job that commit changed.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::{OptionalExtension, TransactionBehavior, params_from_iter};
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
    // NULL outcome: keep the attempt as evidence, even across a reboot.
    open_boot: Option<String>,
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
/// logged and tried at the next interval. A stop cuts the copy being made (`Runner::close`)
/// and the thread ends after removing its `.part`.
pub(crate) fn upkeep(run: Arc<Runner>) {
    let times = run.settings.times.clone();
    let mut next_backup = Instant::now();
    // At once: a process that stopped between a commit and its removals left them to this.
    let mut next_sweep = next_backup;
    // A previous process may have stopped between the prune commit and truncation.
    // Discharge that debt on the first unpaused sweep, even if nothing else expires.
    let mut checkpoint_due = true;
    while !run.stopping() {
        if paused(&run) {
            crate::sys::sleep(Duration::from_millis(200));
            continue;
        }
        for job in run.take_due() {
            sweep_job(&run, &job);
        }
        let now = Instant::now();
        if now >= next_backup {
            let degrades = run.degrades();
            if run.backup_allowed() {
                let answer = backup::check(
                    run.db_path(),
                    run.backups_dir(),
                    || backup_allowed(&run, degrades),
                    |handle| run.copying(Some(handle)),
                );
                run.copying(None);
                if let Err(e) = answer {
                    error!("the daily backup failed, the next check tries again: {e}");
                }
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

// Read restore state on each check, not only at the start of the upkeep pass.
fn backup_allowed(run: &Runner, degrades: u64) -> bool {
    !paused(run) && !run.stopping() && run.degrades() == degrades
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
                    AND NOT EXISTS (SELECT 1 FROM attempts a WHERE a.job = j.id AND a.outcome IS NULL)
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

fn check_checkpoint_state(run: &Runner, degrades: u64) -> Result<(), String> {
    if run.stopping() || run.degraded() || run.degrades() != degrades {
        return Err("the database is stopping or degraded".into());
    }
    Ok(())
}

fn checkpoint_connection(run: &Runner) -> Result<(rusqlite::Connection, u64), String> {
    let degrades = run.degrades();
    check_checkpoint_state(run, degrades)?;
    let path = run.db_path();
    let meta =
        fs::symlink_metadata(path).map_err(|e| format!("cannot inspect the database: {e}"))?;
    if !meta.is_file() {
        return Err("database path is not a regular file".into());
    }
    let conn = crate::db::connect(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::ZERO)
        .map_err(|e| e.to_string())?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA secure_delete = ON;")
        .map_err(|e| e.to_string())?;
    check_checkpoint_state(run, degrades)?;
    Ok((conn, degrades))
}

/// A passive checkpoint on a separate connection between prune batches: keeps the WAL
/// from reaching the auto-checkpoint threshold inside a batch commit, never holding the
/// writer lock and never waiting.
fn passive_checkpoint(run: &Runner) -> Result<bool, String> {
    let (conn, _) = checkpoint_connection(run)?;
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
    let (conn, degrades) = checkpoint_connection(run)?;
    let (_, _, _): (i64, i64, i64) = conn
        .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| e.to_string())?;
    check_checkpoint_state(run, degrades)?;
    let (busy, _, _): (i64, i64, i64) = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| e.to_string())?;
    Ok(busy == 0)
}

/// Never follow a symbolic link: a link itself is removed, its target is untouched.
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    remove_entry(path, &meta)
}

fn remove_entry(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    if !meta.is_dir() {
        return fs::remove_file(path);
    }
    // Linux std uses descriptor-relative removal without following child links.
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            open_up(path)?;
            fs::remove_dir_all(path)
        }
        done => done,
    }
}

/// `remove_tree` of an entry of a folder held open: a job may leave that one unwritable too.
pub(crate) fn remove_child(parent: &Directory, name: &str) -> io::Result<()> {
    let path = parent.path.join(name);
    match remove_tree(&path) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            allow(&parent.file)?;
            remove_tree(&path)
        }
        done => done,
    }
}

/// Holds a folder through no link; unlike opening it, this needs no right on it.
fn pin(path: &Path) -> io::Result<File> {
    const O_PATH: i32 = 0o10_000_000; // Linux
    OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH | O_DIRECTORY | crate::db::O_NOFOLLOW)
        .open(path)
}

/// Gives the owner every right on a folder held by a descriptor, so no name is followed.
fn allow(folder: &File) -> io::Result<()> {
    let mode = folder.metadata()?.mode();
    if mode & 0o700 == 0o700 {
        return Ok(());
    }
    let path = format!("/proc/self/fd/{}", folder.as_raw_fd());
    fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o700))
}

/// `allow` for this folder and every folder below it, through no link.
fn open_up(path: &Path) -> io::Result<()> {
    let pinned = pin(path)?;
    allow(&pinned)?;
    let at = PathBuf::from(format!("/proc/self/fd/{}", pinned.as_raw_fd()));
    // The names first: the listing's own descriptor is not held on the way down.
    let mut below = Vec::new();
    for entry in fs::read_dir(&at)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            below.push(entry.file_name());
        }
    }
    below.iter().try_for_each(|name| open_up(&at.join(name)))
}

pub(crate) fn aside_stamp(name: &str) -> Option<u64> {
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
fn mark_lost(run: &Runner, ids: &[&str]) -> bool {
    if ids.is_empty() {
        return true;
    }
    let answer = run.with_maintenance(|conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for &id in ids {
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

/// 8.1: a reboot empties tmpfs. An untold strict result whose text is gone is stored as lost,
/// not only shown so; false when that could not be done.
pub(crate) fn record_gone_text(run: &Runner) -> bool {
    let read = run.with_maintenance(|conn| {
        let sql = "SELECT id FROM jobs WHERE state = 'succeeded' AND strict = 1
                   AND result_state = 'strict' AND told_at IS NULL";
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    });
    let ids = match read {
        Ok(ids) => ids,
        Err(Error::Refused("stopping") | Error::Degraded(_)) => return false,
        Err(e) => {
            error!("the start cannot look for lost strict results: {e}");
            return false;
        }
    };
    let gone = |id: &&str| {
        let text = run.settings.runtime.join(id).join("result/result.txt");
        fs::symlink_metadata(text).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    };
    let lost: Vec<&str> = ids.iter().map(String::as_str).filter(gone).collect();
    mark_lost(run, &lost)
}

// Linux, like db::O_NOFOLLOW.
const O_DIRECTORY: i32 = 0o200_000;

/// Pin a directory so traversing its children never reopens the ambient path.
pub(crate) struct Directory {
    file: File,
    path: PathBuf,
}

impl Directory {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(O_DIRECTORY | crate::db::O_NOFOLLOW | crate::db::O_NONBLOCK)
            .open(path)?;
        let path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        Ok(Self { file, path })
    }

    /// `open` of a folder of the queue that is to be emptied, whatever rights a job left on it.
    pub(crate) fn open_to_empty(path: &Path) -> io::Result<Self> {
        allow(&pin(path)?)?;
        Self::open(path)
    }

    pub(crate) fn file(&self) -> &File {
        &self.file
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

struct Listed {
    name: String,
    identity: (u64, u64),
    children: Vec<String>,
}

impl Listed {
    fn check(&self, meta: &fs::Metadata) -> io::Result<()> {
        if self.identity != (meta.dev(), meta.ino()) {
            return Err(io::Error::other("entry changed since the sweep listing"));
        }
        Ok(())
    }

    fn open(&self, root: &Directory) -> io::Result<Directory> {
        let path = root.path.join(&self.name);
        // The entry that was listed, before any change of its rights.
        let pinned = pin(&path)?;
        self.check(&pinned.metadata()?)?;
        allow(&pinned)?;
        let dir = Directory::open(&path)?;
        self.check(&dir.file.metadata()?)?;
        Ok(dir)
    }

    fn list_children(&mut self, root: &Directory) -> io::Result<()> {
        let dir = self.open(root)?;
        for child in fs::read_dir(&dir.path)? {
            if let Ok(name) = child?.file_name().into_string() {
                self.children.push(name);
            }
        }
        Ok(())
    }

    fn remove(&self, root: &Directory) -> io::Result<()> {
        let path = root.path.join(&self.name);
        let meta = fs::symlink_metadata(&path)?;
        self.check(&meta)?;
        remove_entry(&path, &meta)
    }
}

#[derive(Clone, Copy, Debug)]
enum Area {
    Runtime,
    Work,
    Asides,
}

struct Listing {
    root: Directory,
    entries: Vec<Listed>,
}

struct Folders {
    runtime: Option<Listing>,
    work: Option<Listing>,
    asides: Option<Listing>,
}

/// 9.4: the sweep repeats every due file deletion and never follows a link.
pub(crate) fn sweep(run: &Runner) {
    // Folders are listed before the rows: a job admitted in between is in no listing and is not touched.
    let folders = list_folders(run);
    sweep_listed(run, folders, None);
}

/// 9.4, "at that commit": the sweep's rules for one job, on its folders alone.
fn sweep_job(run: &Runner, job: &str) {
    let runtime = list_job(&run.settings.runtime, Area::Runtime, job);
    let home = scanned(
        Area::Work,
        "open the folder",
        Directory::open(&run.settings.home),
    );
    let work = home.and_then(|home| list_job(&home.path.join("work"), Area::Work, job));
    let folders = Folders {
        runtime,
        work,
        asides: None,
    };
    sweep_listed(run, folders, Some(job));
}

fn scanned<T>(area: Area, action: &str, result: io::Result<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(e) => {
            warn!(?area, "the sweep cannot {action}: {e}");
            None
        }
    }
}

fn list_area(path: &Path, area: Area) -> Option<Listing> {
    let root = scanned(area, "open the folder", Directory::open(path))?;
    let items = scanned(area, "list the folder", fs::read_dir(&root.path))?;
    let mut entries = Vec::new();
    for item in items {
        let Some(entry) = scanned(area, "read a directory entry", item) else {
            continue;
        };
        // Non-UTF-8 names cannot be queue IDs, scripts or asides.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if matches!(area, Area::Asides) && !name.starts_with("aside-") {
            continue;
        }
        let Some(meta) = scanned(area, "inspect a directory entry", entry.metadata()) else {
            continue;
        };
        entries.extend(listed(&root, area, name, &meta));
    }
    Some(Listing { root, entries })
}

/// An entry of an area as the sweep takes it; `None`: not one it touches.
fn listed(root: &Directory, area: Area, name: String, meta: &fs::Metadata) -> Option<Listed> {
    // An ended job's work link itself goes, never anything behind it.
    if !(meta.is_dir() || matches!(area, Area::Work) && meta.is_symlink()) {
        return None;
    }
    let mut folder = Listed {
        name,
        identity: (meta.dev(), meta.ino()),
        children: Vec::new(),
    };
    if matches!(area, Area::Work)
        && meta.is_dir()
        && let Err(e) = folder.list_children(root)
    {
        warn!(
            "{}: the sweep cannot list the work folder: {e}",
            folder.name
        );
        return None;
    }
    Some(folder)
}

/// The folder of one job in an area, with no look at any other.
fn list_job(path: &Path, area: Area, job: &str) -> Option<Listing> {
    let root = scanned(area, "open the folder", Directory::open(path))?;
    let meta = match fs::symlink_metadata(root.path.join(job)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        found => scanned(area, "inspect a directory entry", found)?,
    };
    let entries = listed(&root, area, job.to_owned(), &meta)
        .into_iter()
        .collect();
    Some(Listing { root, entries })
}

fn list_folders(run: &Runner) -> Folders {
    let runtime = list_area(&run.settings.runtime, Area::Runtime);
    let asides = list_area(&run.settings.home, Area::Asides);
    let work = asides
        .as_ref()
        .and_then(|home| list_area(&home.root.path.join("work"), Area::Work));
    Folders {
        runtime,
        work,
        asides,
    }
}

/// Without a row, only the exact name generated by admission establishes ownership.
fn job_name(name: &str) -> bool {
    name.strip_prefix("q-").is_some_and(|hex| {
        hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// `only`: the folders are those of this job, and no other row is read.
fn sweep_listed(run: &Runner, folders: Folders, only: Option<&str>) {
    let degrades = run.degrades();
    let now = Now::take().0;
    let (of_job, of_its) = only.map_or(("", ""), |_| (" WHERE id = ?1", " WHERE job = ?1"));
    let read = run.with_maintenance(|conn| {
        let jobs: Vec<JobRow> = {
            let sql = "SELECT id, state, revision, current_attempt, strict, ended_at, told_at, result_state FROM jobs";
            let mut stmt = conn.prepare(&format!("{sql}{of_job}"))?;
            let rows = stmt.query_map(params_from_iter(only), |r| {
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
            let sql = "SELECT job, n, revision,
                       CASE WHEN outcome IS NULL THEN boot_id END FROM attempts";
            let mut stmt = conn.prepare(&format!("{sql}{of_its}"))?;
            let rows = stmt.query_map(params_from_iter(only), |r| {
                Ok(AttemptRow {
                    job: r.get(0)?,
                    n: r.get(1)?,
                    revision: r.get(2)?,
                    open_boot: r.get(3)?,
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
    let stopped = || run.stopping() || run.degrades() != degrades;
    let by_id: HashMap<_, _> = jobs.iter().map(|job| (job.id.as_str(), job)).collect();
    let mut by_number = HashMap::new();
    let mut open_jobs = HashSet::new();
    let mut live_scripts = HashSet::new();
    for attempt in &attempts {
        let id = attempt.job.as_str();
        by_number.insert((id, attempt.n), attempt);
        if let Some(boot) = &attempt.open_boot {
            open_jobs.insert(id);
            // A prior boot's worker cannot still use a script. Its attempt folder
            // remains evidence regardless. With no boot identity, err on keeping it.
            if run.boot_id.is_empty() || boot.is_empty() || boot == &run.boot_id {
                live_scripts.insert((id, attempt.revision));
            }
        }
    }

    // Record unread loss even when the tmpfs text is already gone.
    let mut due_text = HashSet::new();
    let mut lost_ids = Vec::new();
    for job in &jobs {
        if !job.strict || open_jobs.contains(job.id.as_str()) {
            continue;
        }
        let ended = job.ended_at.as_deref().and_then(backup::parse_utc);
        if ended.is_some_and(|t| now.saturating_sub(t) >= STRICT_TEXT) {
            due_text.insert(job.id.as_str());
            if job.told_at.is_none() && job.result_state == "strict" {
                lost_ids.push(job.id.as_str());
            }
        }
    }
    let marked = mark_lost(run, &lost_ids);
    if let Some(runtime) = folders.runtime {
        for folder in runtime.entries {
            if stopped() {
                return;
            }
            let name = folder.name.as_str();
            if open_jobs.contains(name) {
                continue;
            }
            let Some(job) = by_id.get(name) else {
                if job_name(name)
                    && let Err(e) = folder.remove(&runtime.root)
                {
                    warn!("{name}: the orphan runtime folder stays: {e}");
                }
                continue;
            };
            let expired = job.told_at.is_some() || due_text.contains(name);
            let declined = matches!(job.state.as_str(), "declined" | "unanswered");
            if !job.strict || !(expired || declined) {
                continue;
            }
            let dir = match folder.open(&runtime.root) {
                Ok(dir) => dir,
                Err(e) => {
                    warn!("{name}: the sweep cannot open the runtime folder: {e}");
                    continue;
                }
            };
            if let Err(e) = remove_child(&dir, "payload") {
                warn!("{name}: the strict payload stays: {e}");
            }
            if expired
                && (marked || job.told_at.is_some() || job.result_state != "strict")
                && let Err(e) = remove_child(&dir, "result")
            {
                warn!("{name}: the strict result stays: {e}");
            }
        }
    }

    if let Some(work) = folders.work {
        for folder in work.entries {
            if stopped() {
                return;
            }
            let name = folder.name.as_str();
            let job = by_id.get(name);
            if !open_jobs.contains(name)
                && job.map_or_else(|| job_name(name), |j| is_terminal(&j.state))
            {
                if let Err(e) = folder.remove(&work.root) {
                    warn!("{name}: the ended or orphan work folder stays: {e}");
                }
                continue;
            }
            let Some(job) = job else { continue };
            if folder.children.is_empty() {
                continue;
            }
            let dir = match folder.open(&work.root) {
                Ok(dir) => dir,
                Err(e) => {
                    warn!("{name}: the sweep cannot reopen the work folder: {e}");
                    continue;
                }
            };
            for child in &folder.children {
                let remove = if let Some(rest) = child.strip_prefix('a') {
                    rest.parse::<i64>()
                        .ok()
                        .is_some_and(|n| match by_number.get(&(name, n)) {
                            Some(a) => a.open_boot.is_none() && a.revision < job.revision,
                            None => n <= job.current_attempt,
                        })
                } else if let Some(rest) = child
                    .strip_prefix("script-")
                    .and_then(|s| s.strip_suffix(".json"))
                {
                    rest.parse::<i64>()
                        .ok()
                        .is_some_and(|r| r < job.revision && !live_scripts.contains(&(name, r)))
                } else {
                    false
                };
                if remove && let Err(e) = remove_child(&dir, child) {
                    warn!("{name}/{child}: the old revision stays: {e}");
                }
            }
        }
    }

    // Asides hold private text and go whole seven days after their restore.
    if let Some(asides) = folders.asides {
        for folder in asides.entries {
            if stopped() {
                return;
            }
            if let Some(made) = aside_stamp(&folder.name)
                && now.saturating_sub(made) >= WEEK
                && let Err(e) = folder.remove(&asides.root)
            {
                warn!("{}: the expired aside stays: {e}", folder.name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::trace::{TraceEvent, TraceEventCodes};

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
        let orphan = home.join("work").join(format!("q-{}", "cd".repeat(16)));
        fs::create_dir_all(orphan.join("a1")).unwrap();
        let unrelated = home.join("work/q-orphan/a1");
        fs::create_dir_all(&unrelated).unwrap();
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
        assert!(!work.join("a4").exists());
        assert!(!orphan.exists(), "an orphan job folder goes");
        assert!(unrelated.is_dir(), "a similar but unrelated name stays");
    }

    #[test]
    fn sweep_leaves_a_job_admitted_after_the_folders_are_listed() {
        let (run, home) = crate::sched::test_runner("keep-sweep-race");
        // Its folder comes when the sweep has read the rows, which do not know it.
        let first = home.join(format!("work/q-{}/a1", "5e".repeat(16)));
        let admitted = first.clone();
        run.with(|conn| {
            conn.trace_v2(
                TraceEventCodes::SQLITE_TRACE_PROFILE,
                Some(move |_: TraceEvent<'_>| fs::create_dir_all(&admitted).unwrap()),
            )?;
            Ok(())
        })
        .unwrap();
        sweep(&run);
        assert!(first.is_dir(), "a job just admitted keeps its work folder");
    }

    #[test]
    fn sweep_removes_runtime_of_a_job_no_row_knows() {
        let (run, _home) = crate::sched::test_runner("keep-sweep-runtime");
        let orphan = run.settings.runtime.join(format!("q-{}", "ab".repeat(16)));
        fs::create_dir_all(orphan.join("result")).unwrap();
        fs::create_dir_all(orphan.join("payload")).unwrap();
        crate::sys::write_file(orphan.join("result/result.txt"), "made up").unwrap();
        let known = crate::sched::test_job(&run, "known", 0);
        let kept = run.settings.runtime.join(&known);
        fs::create_dir_all(kept.join("result")).unwrap();
        let unrelated = run.settings.runtime.join("other-service/result");
        let uppercase = run.settings.runtime.join(format!("q-{}", "AB".repeat(16)));
        fs::create_dir_all(&unrelated).unwrap();
        fs::create_dir_all(&uppercase).unwrap();
        sweep(&run);
        assert!(
            !orphan.exists(),
            "the runtime folder of an unknown job goes"
        );
        assert!(kept.is_dir(), "the runtime folder of a known job stays");
        assert!(unrelated.is_dir());
        assert!(uppercase.is_dir());
    }

    #[test]
    fn substituted_job_links_never_redirect_child_removal() {
        let (run, home) = crate::sched::test_runner("keep-swap");
        let live = crate::sched::test_job(&run, "live", 0);
        let told = crate::sched::test_job(&run, "told", 0);
        run.with(|conn| {
            conn.execute("UPDATE jobs SET revision=2 WHERE id=?1", [&live])?;
            conn.execute(
                "UPDATE jobs SET state='succeeded', strict=1, ended_at=admitted_at,
                 told_at=admitted_at WHERE id=?1",
                [&told],
            )?;
            Ok(())
        })
        .unwrap();
        let work = home.join("work").join(live);
        let runtime = run.settings.runtime.join(told);
        let outside = home.join("outside");
        for dir in [&work, &outside] {
            fs::create_dir_all(dir).unwrap();
            crate::sys::write_file(dir.join("script-1.json"), "{}").unwrap();
        }
        for dir in [&runtime, &outside] {
            fs::create_dir_all(dir.join("result")).unwrap();
            fs::create_dir_all(dir.join("payload")).unwrap();
        }
        let folders = list_folders(&run);
        for dir in [&work, &runtime] {
            crate::sys::rename_file(dir, dir.with_extension("saved")).unwrap();
            std::os::unix::fs::symlink(&outside, dir).unwrap();
        }
        sweep_listed(&run, folders, None);
        assert!(outside.join("script-1.json").is_file());
        assert!(outside.join("result").is_dir());
        assert!(outside.join("payload").is_dir());
        for dir in [&work, &runtime] {
            fs::remove_file(dir).unwrap();
            crate::sys::rename_file(dir.with_extension("saved"), dir).unwrap();
        }
        sweep(&run);
        assert!(!work.join("script-1.json").exists());
        assert!(!runtime.join("result").exists());
        assert!(!runtime.join("payload").exists());
    }

    #[test]
    fn open_attempts_keep_their_rows_and_only_live_scripts() {
        let (run, home) = crate::sched::test_runner("keep-open");
        let job = crate::sched::test_job(&run, "open", 0);
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET state='failed', revision=3, current_attempt=3,
                 ended_at='2020-01-01T00:00:00Z', told_at='2020-01-01T00:00:00Z' WHERE id=?1",
                [&job],
            )?;
            conn.execute(
                "INSERT INTO attempts (job,n,kind,unit,boot_id,revision,dispatched_at,outcome) VALUES
                 (?1,1,'work','u1',?2,1,'2020-01-01T00:00:00Z',NULL),
                 (?1,2,'work','u2',?2,1,'2020-01-01T00:00:00Z','success'),
                 (?1,3,'work','u3','earlier',2,'2020-01-01T00:00:00Z',NULL)",
                [&job, &run.boot_id],
            )?;
            Ok(())
        })
        .unwrap();
        let work = home.join("work").join(&job);
        for n in 1..=3 {
            fs::create_dir_all(work.join(format!("a{n}"))).unwrap();
            crate::sys::write_file(work.join(format!("script-{n}.json")), "{}").unwrap();
        }
        sweep(&run);
        assert!(work.join("a1").is_dir() && work.join("a3").is_dir());
        assert!(!work.join("a2").exists());
        assert!(work.join("script-1.json").is_file());
        assert!(!work.join("script-2.json").exists());
        assert!(work.join("script-3.json").is_file());
        for n in [1, 3] {
            assert!(!prune(&run), "a{n} is still open");
            let settled = run
                .with(|conn| {
                    Ok(conn.execute(
                        "UPDATE attempts SET outcome='lost'
                         WHERE job=?1 AND n=?2 AND outcome IS NULL",
                        rusqlite::params![job, n],
                    )?)
                })
                .unwrap();
            assert_eq!(settled, 1);
        }
        sweep(&run);
        assert!(!work.exists());
        assert!(prune(&run));
    }

    #[test]
    fn checkpoint_never_touches_a_degraded_or_stopped_database() {
        let (run, home) = crate::sched::test_runner("keep-checkpoint");
        let _job = crate::sched::test_job(&run, "cp", 0);
        let wal = home.join("queue.db-wal");
        let before = fs::read(&wal).unwrap();
        assert!(!before.is_empty());
        let db = home.join("queue.db");
        let db_before = fs::read(&db).unwrap();
        run.with(|_| Err::<(), _>(Error::DiskFull)).unwrap_err();
        assert!(run.degraded());
        let refused = checkpoint(&run);
        assert_eq!(
            fs::read(&wal).unwrap(),
            before,
            "a refused checkpoint leaves the WAL alone"
        );
        assert!(refused.is_err());
        assert!(passive_checkpoint(&run).is_err());
        assert_eq!(fs::read(db).unwrap(), db_before);
        assert_eq!(fs::read(&wal).unwrap(), before);

        let (run2, home2) = crate::sched::test_runner("keep-checkpoint-stop");
        let _job = crate::sched::test_job(&run2, "cp", 0);
        let wal2 = home2.join("queue.db-wal");
        let before2 = fs::read(&wal2).unwrap();
        let db2 = home2.join("queue.db");
        let db_before2 = fs::read(&db2).unwrap();
        run2.close();
        let refused = checkpoint(&run2);
        assert_eq!(
            fs::read(&wal2).unwrap(),
            before2,
            "a refused checkpoint leaves the WAL alone"
        );
        assert!(refused.is_err());
        assert!(passive_checkpoint(&run2).is_err());
        assert_eq!(fs::read(db2).unwrap(), db_before2);
        assert_eq!(fs::read(&wal2).unwrap(), before2);
    }

    #[test]
    fn the_restore_gate_also_stops_backups() {
        let (run, _home) = crate::sched::test_runner("keep-paused");
        assert!(!paused(&run));
        run.with(|conn| {
            conn.execute_batch("INSERT INTO meta VALUES ('restore_pending', '1');")?;
            Ok(())
        })
        .unwrap();
        assert!(paused(&run));
        assert!(!backup_allowed(&run, run.degrades()));
        run.with(|conn| {
            conn.execute_batch("DELETE FROM meta WHERE key = 'restore_pending';")?;
            Ok(())
        })
        .unwrap();
        assert!(!paused(&run));
        assert!(backup_allowed(&run, run.degrades()));
    }

    /// A commit stands and the process ends before the removal: the start's own sweep does it,
    /// long before an interval is over, but not while a restore waits for its snapshot.
    #[test]
    fn the_first_sweep_after_a_start_removes_what_a_commit_left() {
        let (mut run, _home) = crate::sched::test_runner("keep-first-sweep");
        Arc::get_mut(&mut run).unwrap().settings.times.sweep_every = Duration::from_secs(3600);
        let job = crate::sched::test_job(&run, "told", 0);
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET state='succeeded', strict=1, result_state='strict',
                 ended_at=admitted_at, told_at=admitted_at WHERE id=?1",
                [&job],
            )?;
            conn.execute_batch("INSERT INTO meta VALUES ('restore_pending', '1');")?;
            Ok(())
        })
        .unwrap();
        let result = run.settings.runtime.join(&job).join("result");
        fs::create_dir_all(&result).unwrap();
        let worker = Arc::clone(&run);
        let thread = crate::sys::thread("test-upkeep", move || upkeep(worker)).unwrap();
        crate::sys::sleep(Duration::from_millis(300));
        let paused = result.exists();
        run.with(|conn| {
            conn.execute_batch("DELETE FROM meta WHERE key = 'restore_pending';")?;
            Ok(())
        })
        .unwrap();
        let until = Instant::now().checked_add(Duration::from_secs(5)).unwrap();
        while result.exists() && Instant::now() < until {
            crate::sys::sleep(Duration::from_millis(10));
        }
        run.close();
        thread.join().unwrap();
        assert_eq!((paused, result.exists()), (true, false));
    }

    #[test]
    fn upkeep_is_paused_while_restore_reconciliation_stands() {
        let (mut run, _home) = crate::sched::test_runner("keep-restore-gate");
        Arc::get_mut(&mut run).unwrap().settings.times.sweep_every = Duration::from_millis(5);
        let job = crate::sched::test_job(&run, "restore-gate", 0);
        run.with(|conn| {
            conn.execute(
                "INSERT INTO news (job,state,at,applied) VALUES (?1,'queued','2020-01-01T00:00:00Z','[]')",
                [&job],
            )?;
            conn.execute_batch("INSERT INTO meta VALUES ('restore_pending', '1');")?;
            Ok(())
        })
        .unwrap();

        let worker = Arc::clone(&run);
        let thread = crate::sys::thread("test-upkeep", move || upkeep(worker)).unwrap();
        crate::sys::sleep(Duration::from_millis(100));
        run.close();
        thread.join().unwrap();

        let conn =
            crate::db::connect(run.db_path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let remains = conn
            .prepare("SELECT 1 FROM news WHERE job = ?1 AND at = '2020-01-01T00:00:00Z'")
            .unwrap()
            .exists([&job])
            .unwrap();
        assert!(
            remains,
            "upkeep leaves expired news alone during restore reconciliation"
        );
    }
}

#[cfg(test)]
mod guard_upkeep {
    use super::*;
    use crate::sched::{test_job, test_runner};
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use std::sync::Mutex;

    #[test]
    fn prune_bounds_each_writer_transaction() {
        for (news, jobs) in [(1001, 0), (0, 201)] {
            let (run, _home) = test_runner("keep-batch-guard");
            let live = test_job(&run, "live", 0);
            let commits = Arc::new(Mutex::new(0usize));
            let observed = Arc::clone(&commits);
            run.with(|conn| {
                conn.execute(
                    "WITH RECURSIVE c(n) AS (SELECT 1 WHERE ?1 > 0 UNION ALL SELECT n+1 FROM c WHERE n<?1)
                     INSERT INTO news (job,state,at,applied)
                     SELECT ?2,'queued','2020-01-01T00:00:00Z','[]' FROM c",
                    rusqlite::params![news, live],
                )?;
                conn.execute(
                    "WITH RECURSIVE c(n) AS (SELECT 1 WHERE ?1 > 0 UNION ALL SELECT n+1 FROM c WHERE n<?1)
                     INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,ended_at,told_at,result_state)
                     SELECT 'old-'||n,1000+n,1000+n,'podcast',0,'{}','T','d','m','[]','succeeded',1,1,
                       '2020-01-01T00:00:00Z','2020-01-01T00:00:00Z','2020-01-01T00:00:00Z','ordinary' FROM c",
                    [jobs],
                )?;
                conn.trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |event: TraceEvent<'_>| {
                        if let TraceEvent::Stmt(stmt, _) = event
                            && stmt.sql().starts_with("COMMIT")
                        {
                            let mut count = observed.lock().unwrap();
                            *count = count.saturating_add(1);
                        }
                    }),
                )?;
                Ok(())
            })
            .unwrap();
            let (deleted, batches) = prune_batches(&run);
            let remaining = run
                .with(|conn| {
                    conn.trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)?;
                    Ok(conn.query_row(
                        "SELECT (SELECT count(*) FROM news WHERE at='2020-01-01T00:00:00Z')
                          + (SELECT count(*) FROM jobs WHERE id LIKE 'old-%')",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
                .unwrap();
            // Two deleting commits, each under a separate writer lock, then an empty pass.
            let commits = *commits.lock().unwrap();
            assert_eq!(
                (deleted, batches, commits, remaining),
                (true, 2, 3, 0),
                "prune commits at most 1000 expired news or 200 eligible jobs per writer batch"
            );
        }
    }

    #[test]
    fn folders_a_job_made_unwritable_go_and_nothing_behind_a_link_changes() {
        let (run, home) = test_runner("keep-unwritable");
        let ended = test_job(&run, "ended", 0);
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET state='succeeded', strict=1, result_state='strict',
                 ended_at=admitted_at, told_at=admitted_at",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let work = home.join("work").join(&ended);
        let runtime = run.settings.runtime.join(&ended);
        let sealed = home.join("work").join(format!("q-{}", "ef".repeat(16)));
        let outside = home.join("outside");
        for folder in [
            &work.join("a1/ro"),
            &runtime.join("result/ro"),
            &sealed,
            &outside,
        ] {
            fs::create_dir_all(folder).unwrap();
            crate::sys::write_file(folder.join("text"), "made up").unwrap();
        }
        std::os::unix::fs::symlink(&outside, work.join("a1/ro/link")).unwrap();
        let mode = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(&outside, 0o500);
        mode(&work.join("a1/ro"), 0o500);
        mode(&runtime.join("result/ro"), 0o500);
        // The job's own folder on tmpfs, and one that cannot even be listed.
        mode(&runtime, 0o500);
        mode(&sealed, 0o000);
        sweep(&run);
        let left: Vec<_> = [work, runtime.join("result"), sealed]
            .into_iter()
            .filter(|path| path.exists())
            .collect();
        let outside_mode = fs::metadata(&outside).unwrap().mode() & 0o777;
        mode(&outside, 0o700);
        assert_eq!((left, outside_mode), (Vec::new(), 0o500));
        assert!(outside.join("text").is_file());
    }

    #[test]
    fn folders_that_may_not_be_read_are_emptied_too() {
        let (run, home) = test_runner("keep-unreadable");
        let mut jobs = Vec::new();
        for (n, mode) in [0o300, 0o100, 0o000].into_iter().enumerate() {
            let told = test_job(&run, &format!("told-{n}"), 0);
            let live = test_job(&run, &format!("live-{n}"), 0);
            run.with(|conn| {
                conn.execute(
                    "UPDATE jobs SET state='succeeded', strict=1, result_state='strict',
                     ended_at=admitted_at, told_at=admitted_at WHERE id=?1",
                    [&told],
                )?;
                conn.execute("UPDATE jobs SET revision=2 WHERE id=?1", [&live])?;
                Ok(())
            })
            .unwrap();
            let runtime = run.settings.runtime.join(told);
            let work = home.join("work").join(live);
            let result = runtime.join("result/result.txt");
            let script = work.join("script-1.json");
            fs::create_dir_all(runtime.join("result")).unwrap();
            fs::create_dir_all(&work).unwrap();
            for (folder, file) in [(&runtime, &result), (&work, &script)] {
                crate::sys::write_file(file, "made up").unwrap();
                fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
            }
            jobs.push((mode, [(runtime, result), (work, script)]));
        }
        sweep(&run);
        let mut left = Vec::new();
        for (mode, both) in jobs {
            for (folder, file) in both {
                // What may not be searched hides its files from the question too.
                fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
                if file.exists() {
                    left.push((mode, file));
                }
            }
        }
        assert_eq!(left, []);
    }

    #[test]
    fn a_link_where_a_folder_stood_gives_no_rights_behind_it() {
        let home = crate::helpers::test_folder("keep-open-link");
        let outside = home.join("outside");
        let link = home.join("swapped");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o500)).unwrap();
        let opened = open_up(&link).is_ok();
        let mode = fs::metadata(&outside).unwrap().mode() & 0o777;
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!((opened, mode), (false, 0o500));
    }

    #[test]
    fn one_failed_work_removal_does_not_stop_the_sweep() {
        let (run, home) = test_runner("keep-failure-guard");
        let first = format!("q-{}", "ab".repeat(16));
        let second = format!("q-{}", "cd".repeat(16));
        let work = home.join("work");
        let bad = work.join(&first);
        let good = work.join(&second);
        fs::create_dir_all(&bad).unwrap();
        fs::create_dir_all(&good).unwrap();
        let mut folders = list_folders(&run);
        folders
            .work
            .as_mut()
            .unwrap()
            .entries
            .sort_by(|a, b| a.name.cmp(&b.name));
        // The stale entry fails its identity check regardless of process privileges.
        crate::sys::rename_file(&bad, work.join("moved")).unwrap();
        fs::create_dir(&bad).unwrap();
        sweep_listed(&run, folders, None);
        assert_eq!(
            (bad.is_dir(), good.exists()),
            (true, false),
            "a failed removal leaves its replacement but not the next orphan"
        );
    }

    #[test]
    fn strict_loss_rechecks_whether_each_result_was_told() {
        let (run, _home) = test_runner("keep-told-guard");
        let told = test_job(&run, "told", 0);
        let unread = test_job(&run, "unread", 0);
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET state='succeeded', strict=1, result_state='strict',
                 ended_at='2020-01-01T00:00:00Z' WHERE id IN (?1, ?2)",
                [&told, &unread],
            )?;
            // This acknowledgement arrives after both IDs were selected for cleanup.
            conn.execute("UPDATE jobs SET told_at=ended_at WHERE id=?1", [&told])?;
            Ok(())
        })
        .unwrap();
        let committed = mark_lost(&run, &[&told, &unread]);
        let states = run
            .with(|conn| {
                let state = |id: &str| {
                    conn.query_row("SELECT result_state FROM jobs WHERE id=?1", [id], |row| {
                        row.get::<_, String>(0)
                    })
                };
                Ok((state(&told)?, state(&unread)?))
            })
            .unwrap();
        assert_eq!(
            (committed, states.0.as_str(), states.1.as_str()),
            (true, "strict", "lost"),
            "a strict result told after selection cannot be marked lost"
        );
    }
}
