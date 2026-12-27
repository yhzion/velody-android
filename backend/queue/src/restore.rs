//! Restore and going back (design 10, plan K11-K17): the lock, the backup read-only and
//! immutable, the proof that every owned unit is stopped, the marker, the aside folder,
//! the marked copy in rollback-journal mode, publication and the marker's end. Every
//! step leaves either the old folder or a marker that blocks the start with advice.
use crate::config::UnitPrefix;
use crate::db::{self, DbError};
use crate::helpers;
use crate::store::rules::Now;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
pub(crate) const MARKER: &str = "restore-in-progress";
const PART: &str = "queue.db.part";
const MOVES: [&str; 9] = [
    "queue.db",
    "queue.db-wal",
    "queue.db-shm",
    "queue.db-journal",
    "queue.db.part",
    "queue.db.part-journal",
    "queue.db.part-wal",
    "queue.db.part-shm",
    "work",
];
const TABLES: [&str; 8] = [
    "meta",
    "jobs",
    "order_keys",
    "attempts",
    "effects",
    "slots",
    "news",
    "stray_limits",
];
const TERMINAL: [&str; 8] = [
    "succeeded",
    "failed",
    "cancelled",
    "declined",
    "unanswered",
    "expired",
    "replaced",
    "unknown",
];
const HOUR: u64 = 3_600;
const WEEK: u64 = 7 * 86_400;
#[derive(Debug)]
pub struct Fail {
    pub code: i32,
    pub message: String,
}
impl Fail {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn one(message: impl Into<String>) -> Self {
        Self::new(1, message)
    }
}
impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        Self::one(format!("restore refused: {e}"))
    }
}
impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Self::one(format!("restore refused: {e}"))
    }
}
type R<T> = Result<T, Fail>;
/// `velody-queue restore backups/<file>`: 0 done, 5 lock held, 3 newer schema, 2 usage or
/// installation, 1 any other refusal.
pub fn run(arg: Option<&OsStr>) -> i32 {
    let Some(arg) = arg.and_then(|a| a.to_str()) else {
        eprintln!("usage: velody-queue restore backups/<file>.db");
        return 2;
    };
    match restore(arg) {
        Ok(aside) => {
            eprintln!("restored {arg}; the earlier files are in {aside}");
            0
        }
        Err(f) => {
            eprintln!("{}", f.message);
            f.code
        }
    }
}
fn restore_home() -> R<PathBuf> {
    if let Some(home) = std::env::var_os("VELODY_QUEUE_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Fail::new(2, "no home directory for the queue"))?;
    Ok(PathBuf::from(home).join(".local/share/velody/queue"))
}
fn valid_arg(arg: &str) -> bool {
    if arg.contains("..") {
        return false;
    }
    let Some(stem) = arg
        .strip_prefix("backups/")
        .and_then(|n| n.strip_suffix(".db"))
    else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
fn uri(path: &Path, query: &str) -> io::Result<String> {
    let abs = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut out = String::from("file:");
    for &b in abs.as_os_str().as_bytes() {
        if b == b'/' || b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out.push('?');
    out.push_str(query);
    Ok(out)
}
fn ro_conn(path: &Path, immutable: bool) -> Result<Connection, String> {
    let query = if immutable {
        "mode=ro&immutable=1"
    } else {
        "mode=ro"
    };
    let uri = uri(path, query).map_err(|e| e.to_string())?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    Connection::open_with_flags(&uri, flags).map_err(|e| e.to_string())
}
fn validate(path: &Path) -> R<i64> {
    let bad = |e: rusqlite::Error| Fail::one(format!("not a database: {e}"));
    let conn = ro_conn(path, true).map_err(Fail::one)?;
    conn.execute_batch("PRAGMA secure_delete = ON;")
        .map_err(bad)?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(bad)?;
    if check != "ok" {
        return Err(Fail::one(format!("quick_check says {check}")));
    }
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(bad)?;
    if version > db::SCHEMA_VERSION {
        return Err(Fail::new(
            3,
            format!(
                "schema {version} is newer than the supported {}",
                db::SCHEMA_VERSION
            ),
        ));
    }
    let names: HashSet<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .map_err(bad)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(bad)?;
        rows.collect::<Result<_, _>>().map_err(bad)?
    };
    let required: &[&str] = match version {
        1 => &["meta"],
        2 => &TABLES,
        _ => return Err(Fail::one(format!("unsupported schema {version}"))),
    };
    for table in required {
        if !names.contains(*table) {
            return Err(Fail::one(format!("missing table {table}")));
        }
    }
    Ok(version)
}
fn call_systemctl(args: &[&str]) -> Option<Vec<u8>> {
    let mut child = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let buf = reader.join().ok()?;
                return status.success().then_some(buf);
            }
            Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}
struct Shown {
    id: String,
    active: String,
    cgroup: String,
}
fn parse_show(text: &str) -> Result<Vec<Shown>, ()> {
    let mut out = Vec::new();
    for block in text
        .trim_end()
        .split("\n\n")
        .filter(|b| !b.trim().is_empty())
    {
        let (mut id, mut active, mut cgroup) = (None, None, None);
        for line in block.lines() {
            if let Some((key, value)) = line.split_once('=') {
                match key {
                    "Id" => id = Some(value.to_owned()),
                    "ActiveState" => active = Some(value.to_owned()),
                    "ControlGroup" => cgroup = Some(value.to_owned()),
                    _ => {}
                }
            }
        }
        out.push(Shown {
            id: id.ok_or(())?,
            active: active.ok_or(())?,
            cgroup: cgroup.ok_or(())?,
        });
    }
    Ok(out)
}
fn units_stopped(prefix: &str) -> R<()> {
    let pattern = format!("{prefix}-*");
    let silent = || {
        Fail::one(format!(
            "the manager did not answer about units of {prefix}; stop them or fix systemd first"
        ))
    };
    let listing = call_systemctl(&[
        "list-units",
        "--all",
        "--no-legend",
        "--output=json",
        &pattern,
    ])
    .ok_or_else(silent)?;
    #[derive(Deserialize)]
    struct Listed {
        unit: String,
    }
    let units: Vec<Listed> = serde_json::from_slice(&listing).map_err(|_| {
        Fail::one(format!(
            "the manager's list of units of {prefix} cannot be read"
        ))
    })?;
    let own = format!("{prefix}-");
    let targets: Vec<String> = units
        .into_iter()
        .map(|u| u.unit)
        .filter(|u| u.starts_with(&own))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let mut args = vec![
        "show",
        "--all",
        "-p",
        "Id,LoadState,ActiveState,ControlGroup,WorkingDirectory",
    ];
    args.extend(targets.iter().map(String::as_str));
    let text = call_systemctl(&args).ok_or_else(silent)?;
    let text = std::str::from_utf8(&text)
        .map_err(|_| Fail::one("the manager's answer about units cannot be read"))?;
    let shown = parse_show(text)
        .map_err(|()| Fail::one("the manager's answer about units cannot be read"))?;
    let got: HashSet<&str> = shown.iter().map(|u| u.id.as_str()).collect();
    let want: HashSet<&str> = targets.iter().map(String::as_str).collect();
    if got != want {
        return Err(Fail::one(format!(
            "the manager did not answer for every unit of {prefix}"
        )));
    }
    for unit in shown {
        if !unit.id.starts_with(&own) {
            return Err(Fail::one(format!(
                "the manager named a unit that is not ours: {}",
                unit.id
            )));
        }
        if (unit.active != "inactive" && unit.active != "failed") || !unit.cgroup.is_empty() {
            let cgroup = if unit.cgroup.is_empty() {
                "none"
            } else {
                unit.cgroup.as_str()
            };
            return Err(Fail::one(format!(
                "unit {} is {} with cgroup {}; stop it first",
                unit.id, unit.active, cgroup
            )));
        }
    }
    Ok(())
}
fn ensure_marker(marker: &Path, home: &Path) -> R<()> {
    if fs::symlink_metadata(marker).is_ok() {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(db::O_NOFOLLOW)
            .open(marker)?;
        file.set_permissions(Permissions::from_mode(0o600))?;
        file.sync_all()?;
    } else {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(db::O_NOFOLLOW)
            .open(marker)?;
        file.set_permissions(Permissions::from_mode(0o600))?;
        file.write_all(b"restore in progress\n")?;
        file.sync_all()?;
    }
    helpers::sync_dir(home)?;
    Ok(())
}
fn make_aside(home: &Path, now: Now) -> R<PathBuf> {
    let digits: String = now.text().chars().filter(char::is_ascii_digit).collect();
    let stamp = digits
        .get(..8)
        .zip(digits.get(8..))
        .map(|(a, b)| format!("{a}-{b}"))
        .ok_or_else(|| Fail::one("the clock cannot name the aside folder"))?;
    for n in 0..10_000u32 {
        let path = home.join(format!("aside-{stamp}-{n}"));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {
                fs::set_permissions(&path, Permissions::from_mode(0o700))?;
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(Fail::one("no free aside folder name"))
}
fn copy_backup(backup: &Path, part: &Path) -> R<()> {
    let mut src = OpenOptions::new()
        .read(true)
        .custom_flags(db::O_NOFOLLOW)
        .open(backup)?;
    let mut dst = helpers::create_private(part)?;
    let mut buf = [0u8; 65_536];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
    }
    dst.sync_all()?;
    Ok(())
}
#[derive(Default)]
struct Floors {
    order_no: i64,
    gap_seq: i64,
    news_seq: i64,
}
fn aside_db_once(path: &Path, immutable: bool) -> Option<(i64, i64, i64)> {
    let conn = ro_conn(path, immutable).ok()?;
    conn.execute_batch("PRAGMA secure_delete = ON;").ok()?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .ok()?;
    if check != "ok" {
        return None;
    }
    let num = |key: &str| -> Option<i64> {
        let text: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .ok()?;
        match text {
            None => Some(0),
            Some(t) => t.parse().ok(),
        }
    };
    let order = num("order_no")?;
    let gap = num("gap_seq")?;
    let news: i64 = conn
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'news'",
            [],
            |r| r.get(0),
        )
        .optional()
        .ok()?
        .unwrap_or(0);
    Some((order, gap, news))
}
fn aside_db(path: &Path) -> Option<(i64, i64, i64)> {
    aside_db_once(path, false).or_else(|| aside_db_once(path, true))
}
fn aside_floors(home: &Path) -> R<(Floors, HashMap<String, i64>)> {
    let mut floors = Floors::default();
    let mut folders = HashMap::new();
    let mut names: Vec<String> = fs::read_dir(home)?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("aside-"))
        .collect();
    names.sort();
    for name in names {
        let aside = home.join(&name);
        if !fs::symlink_metadata(&aside).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let db = aside.join("queue.db");
        if fs::symlink_metadata(&db).is_ok_and(|m| m.is_file() && m.len() > 0)
            && let Some((order, gap, news)) = aside_db(&db)
        {
            floors.order_no = floors.order_no.max(order);
            floors.gap_seq = floors.gap_seq.max(gap);
            floors.news_seq = floors.news_seq.max(news);
        }
        let work = aside.join("work");
        if !fs::symlink_metadata(&work).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let Ok(jobs) = fs::read_dir(&work) else {
            continue;
        };
        for job in jobs.flatten() {
            if !job.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(job_name) = job.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(entries) = fs::read_dir(job.path()) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(rest) = name.to_str().and_then(|s| s.strip_prefix('a')) else {
                    continue;
                };
                if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                let Ok(n) = rest.parse::<i64>() else { continue };
                folders
                    .entry(job_name.clone())
                    .and_modify(|m: &mut i64| *m = (*m).max(n))
                    .or_insert(n);
            }
        }
    }
    Ok((floors, folders))
}
fn part_num(conn: &Connection, key: &str) -> R<i64> {
    let text: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?;
    match text {
        None => Ok(0),
        Some(t) => t
            .parse()
            .map_err(|_| Fail::one(format!("meta.{key} is no number"))),
    }
}
struct JobRow {
    id: String,
    kind: String,
    state: String,
    revision: i64,
    current_attempt: i64,
    cancel_at: Option<String>,
    uncertain_deadline: Option<String>,
    match_key: String,
    order_no: i64,
}
struct Waiting {
    id: String,
    match_key: String,
    order_no: i64,
    counted: i64,
}
fn mark(part: &Path, home: &Path, now: Now) -> R<()> {
    let mut conn = Connection::open_with_flags(part, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(1))?;
    conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA journal_mode = DELETE; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 1 {
        db::migrate(&mut conn)
            .map_err(|e| Fail::one(format!("migration of the copy failed: {e}")))?;
    }
    let now_text = now.text();
    let later_week = now.after(WEEK);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE attempts SET outcome = 'lost', recorded_at = ?1 WHERE outcome IS NULL",
        [&now_text],
    )?;
    tx.execute("DELETE FROM slots", [])?;
    let news_top: i64 = tx
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'news'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    tx.execute("DELETE FROM news", [])?;
    let (floors, folders) = aside_floors(home)?;
    let gap = part_num(&tx, "gap_seq")?
        .max(news_top)
        .max(floors.gap_seq)
        .max(floors.news_seq);
    let order = part_num(&tx, "order_no")?.max(floors.order_no);
    tx.execute("INSERT INTO meta (key, value) VALUES ('gap_seq', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [gap.to_string()])?;
    tx.execute("INSERT INTO meta (key, value) VALUES ('order_no', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [order.to_string()])?;
    let seq = news_top.max(floors.news_seq).max(gap);
    let changed = tx.execute(
        "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'news'",
        [seq],
    )?;
    if changed == 0 {
        tx.execute(
            "INSERT INTO sqlite_sequence (name, seq) VALUES ('news', ?1)",
            [seq],
        )?;
    }
    tx.execute("INSERT INTO meta (key, value) VALUES ('restore_pending', '1') ON CONFLICT(key) DO UPDATE SET value = excluded.value", [])?;
    tx.execute(
        "DELETE FROM meta WHERE key IN ('episode_id', 'episode_since', 'episode_order_no')",
        [],
    )?;
    let jobs: Vec<JobRow> = {
        let mut stmt = tx.prepare("SELECT id, kind, state, revision, current_attempt, cancel_at, uncertain_deadline, match_key, order_no FROM jobs")?;
        let rows = stmt.query_map([], |r| {
            Ok(JobRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                state: r.get(2)?,
                revision: r.get(3)?,
                current_attempt: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                cancel_at: r.get(5)?,
                uncertain_deadline: r.get(6)?,
                match_key: r.get(7)?,
                order_no: r.get(8)?,
            })
        })?;
        rows.collect::<Result<_, _>>()?
    };
    let mut waiting: Vec<Waiting> = Vec::new();
    for j in &jobs {
        let high = j
            .current_attempt
            .max(folders.get(&j.id).copied().unwrap_or(0))
            .max(tx.query_row(
                "SELECT coalesce(max(n), 0) FROM attempts WHERE job = ?1",
                [&j.id],
                |r| r.get::<_, i64>(0),
            )?);
        tx.execute(
            "UPDATE jobs SET current_attempt = ?1 WHERE id = ?2",
            rusqlite::params![high, &j.id],
        )?;
        let effect_kind = j.kind != "podcast"
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM effects WHERE job = ?1)",
                [&j.id],
                |r| r.get::<_, i64>(0),
            )? != 0;
        if TERMINAL.contains(&j.state.as_str()) {
            if effect_kind {
                tx.execute("UPDATE jobs SET restored = 1 WHERE id = ?1", [&j.id])?;
            }
            continue;
        }
        let counted: i64 = tx.query_row(
            "SELECT count(*) FROM attempts WHERE job = ?1 AND revision = ?2 AND outcome IS NOT NULL AND outcome <> 'never_ran'",
            rusqlite::params![&j.id, j.revision], |r| r.get(0))?;
        if effect_kind {
            tx.execute("UPDATE effects SET state = 'unknown' WHERE job = ?1 AND state IN ('proposed', 'approved', 'dispatched')", [&j.id])?;
            let deadline = match j.uncertain_deadline.as_deref() {
                Some(existing) if existing < later_week.as_str() => existing.to_owned(),
                _ => later_week.clone(),
            };
            tx.execute("UPDATE jobs SET state = 'uncertain', restored = 1, restore_question = 1, uncertain_deadline = ?1, retry_at = NULL, age_deadline = NULL, approval_deadline = NULL, stop_sent_at = NULL, stop_escalated_at = NULL, version = version + 1 WHERE id = ?2",
                rusqlite::params![&deadline, &j.id])?;
            continue;
        }
        if j.cancel_at.is_some() {
            tx.execute("UPDATE jobs SET state = 'cancelled', ended_at = ?1, retry_at = NULL, age_deadline = NULL, approval_deadline = NULL, uncertain_deadline = NULL, version = version + 1 WHERE id = ?2",
                rusqlite::params![&now_text, &j.id])?;
        } else if counted >= 3 {
            tx.execute("UPDATE jobs SET state = 'failed', last_code = 'lost', ended_at = ?1, retry_at = NULL, age_deadline = NULL, approval_deadline = NULL, uncertain_deadline = NULL, version = version + 1 WHERE id = ?2",
                rusqlite::params![&now_text, &j.id])?;
        } else if j.state == "uncertain" {
            let deadline = match j.uncertain_deadline.as_deref() {
                Some(existing) if existing < later_week.as_str() => existing.to_owned(),
                _ => later_week.clone(),
            };
            tx.execute("UPDATE jobs SET restore_question = 1, uncertain_deadline = ?1, version = version + 1 WHERE id = ?2",
                rusqlite::params![&deadline, &j.id])?;
        } else {
            waiting.push(Waiting {
                id: j.id.clone(),
                match_key: j.match_key.clone(),
                order_no: j.order_no,
                counted,
            });
        }
    }
    for j in &waiting {
        let rival = waiting
            .iter()
            .filter(|o| o.match_key == j.match_key && o.order_no > j.order_no)
            .max_by_key(|o| o.order_no);
        if let Some(rival) = rival {
            tx.execute("UPDATE jobs SET state = 'replaced', replaced_by = ?1, ended_at = ?2, told_at = ?2, retry_at = NULL, age_deadline = NULL, version = version + 1 WHERE id = ?3",
                rusqlite::params![&rival.id, &now_text, &j.id])?;
        } else if j.counted == 0 {
            let age = now.after(HOUR);
            tx.execute("UPDATE jobs SET state = 'queued', age_deadline = ?1, retry_at = NULL, approval_deadline = NULL, uncertain_deadline = NULL, cancel_at = NULL, stop_sent_at = NULL, stop_escalated_at = NULL, version = version + 1 WHERE id = ?2",
                rusqlite::params![&age, &j.id])?;
        } else {
            tx.execute("UPDATE jobs SET state = 'queued', age_deadline = NULL, retry_at = NULL, approval_deadline = NULL, uncertain_deadline = NULL, cancel_at = NULL, stop_sent_at = NULL, stop_escalated_at = NULL, version = version + 1 WHERE id = ?1", [&j.id])?;
        }
    }
    tx.commit()?;
    Ok(())
}
fn restore(arg: &str) -> R<String> {
    if !valid_arg(arg) {
        return Err(Fail::new(
            2,
            format!("usage: velody-queue restore backups/<file>.db, not {arg}"),
        ));
    }
    let home = restore_home()?;
    let backups = home.join("backups");
    if !fs::metadata(&home).is_ok_and(|m| m.is_dir())
        || !fs::symlink_metadata(&backups).is_ok_and(|m| m.is_dir() && !m.is_symlink())
    {
        return Err(Fail::new(
            2,
            format!("no backups folder under {}", home.display()),
        ));
    }
    let backup = home.join(arg);
    if !fs::symlink_metadata(&backup).is_ok_and(|m| m.is_file() && !m.is_symlink()) {
        return Err(Fail::new(
            2,
            format!("no backup {arg} under {}", home.display()),
        ));
    }
    let _lock = db::take_lock(&home).map_err(|e| match e {
        DbError::Locked => Fail::new(5, "queue.lock is held by another instance; stop it first"),
        other => Fail::new(2, format!("queue.lock in {}: {other}", home.display())),
    })?;
    validate(&backup)?;
    let prefix = UnitPrefix::from_env().map_err(|e| Fail::new(2, e.to_string()))?;
    units_stopped(prefix.as_str())?;
    let marker = home.join(MARKER);
    ensure_marker(&marker, &home)?;
    let aside = make_aside(&home, Now::take())?;
    for name in MOVES {
        let src = home.join(name);
        if fs::symlink_metadata(&src).is_ok() {
            fs::rename(&src, aside.join(name))?;
        }
    }
    helpers::sync_dir(&home)?;
    helpers::sync_dir(&aside)?;
    let part = home.join(PART);
    copy_backup(&backup, &part)?;
    mark(&part, &home, Now::take())?;
    File::open(&part)?.sync_all()?;
    fs::rename(&part, home.join("queue.db"))?;
    helpers::sync_dir(&home)?;
    fs::remove_file(&marker)?;
    helpers::sync_dir(&home)?;
    let name = aside
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("aside")
        .to_owned();
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_stay_inside_backups() {
        for good in ["backups/queue-20261220-090000.db", "backups/a_b-1.2.db"] {
            assert!(valid_arg(good), "{good}");
        }
        for bad in [
            "",
            "queue-20261220-090000.db",
            "backups/../queue.db",
            "backups/queue.db.part",
            "backups/.db",
            "backups/a/b.db",
            "/home/nobody/queue.db",
        ] {
            assert!(!valid_arg(bad), "{bad}");
        }
    }

    #[test]
    fn a_uri_encodes_what_sqlite_would_misread() {
        let text = uri(Path::new("/tmp/a#b?c% d/x.db"), "mode=ro").unwrap();
        assert_eq!(text, "file:/tmp/a%23b%3Fc%25%20d/x.db?mode=ro");
    }

    #[test]
    fn a_show_answer_names_the_unit_and_its_cgroup() {
        let text = "Id=vqt-a-q-00.service\nLoadState=loaded\nActiveState=inactive\nControlGroup=\nWorkingDirectory=/x\n\nId=vqt-a-q-01.service\nActiveState=active\nControlGroup=/slice\n";
        let shown = parse_show(text).unwrap();
        assert_eq!(shown.len(), 2);
        assert_eq!(
            (shown[0].id.as_str(), shown[0].active.as_str()),
            ("vqt-a-q-00.service", "inactive")
        );
        assert!(shown[0].cgroup.is_empty());
        assert_eq!(shown[1].cgroup, "/slice");
        assert!(parse_show("Id=only\n").is_err());
    }

    fn older_file(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('order_no', '7');
             INSERT INTO meta VALUES ('episode_id', 'velody-pod-old');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    #[test]
    fn mark_migrates_and_floors_counters_from_asides() {
        let folder = helpers::test_folder("restore-mark");
        let home = folder.join("home");
        fs::create_dir(&home).unwrap();
        let aside = home.join("aside-20260101-000000-0");
        fs::create_dir(&aside).unwrap();
        let db = aside.join("queue.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('order_no', '9');
             INSERT INTO meta VALUES ('gap_seq', '3');
             CREATE TABLE news (seq INTEGER PRIMARY KEY AUTOINCREMENT, x TEXT);
             INSERT INTO sqlite_sequence (name, seq) VALUES ('news', 11);",
        )
        .unwrap();
        drop(conn);
        fs::create_dir_all(aside.join("work/q-1/a5")).unwrap();
        let part = home.join(PART);
        older_file(&part);
        mark(&part, &home, Now(1_700_000_000)).unwrap();
        let conn = Connection::open(&part).unwrap();
        let num = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(num("PRAGMA user_version"), 2);
        assert_eq!(
            conn.query_row(
                "SELECT value FROM meta WHERE key = 'restore_pending'",
                [],
                |r| { r.get::<_, String>(0) }
            )
            .unwrap(),
            "1"
        );
        assert_eq!(part_num(&conn, "order_no").unwrap(), 9);
        assert_eq!(part_num(&conn, "gap_seq").unwrap(), 11);
        assert_eq!(
            num("SELECT seq FROM sqlite_sequence WHERE name = 'news'"),
            11
        );
        assert_eq!(
            num("SELECT count(*) FROM meta WHERE key LIKE 'episode_%'"),
            0
        );
    }

    #[test]
    fn mark_brings_every_unfinished_state_to_section_ten() {
        let folder = helpers::test_folder("restore-jobs");
        let home = folder.join("home");
        fs::create_dir(&home).unwrap();
        let aside = home.join("aside-20260101-000000-0");
        fs::create_dir_all(aside.join("work/q-x1/a5")).unwrap();
        let part = home.join(PART);
        older_file(&part);
        let mut conn = Connection::open(&part).unwrap();
        db::migrate(&mut conn).unwrap();
        conn.execute_batch(
            "INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
             VALUES
             ('q-q1',1,1,'podcast',0,'{}','T','d','m','[]','queued',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary'),
             ('q-q2',2,2,'podcast',0,'{}','T','d','m','[]','queued',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary'),
             ('q-r1',3,3,'podcast',0,'{}','T','d','r','[]','retry_wait',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary'),
             ('q-x1',4,4,'podcast',0,'{}','T','d','x','[]','retry_wait',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary'),
             ('q-c1',5,5,'podcast',0,'{}','T','d','c','[]','running',1,1,'2026-01-01T00:00:00Z',0,1,'ordinary'),
             ('q-a1',6,6,'file_task',0,'{}','T','d','a','[]','awaiting_user',1,1,'2026-01-01T00:00:00Z',0,1,'ordinary'),
             ('q-t2',7,7,'file_task',0,'{}','T','d','t','[]','failed',1,1,'2026-01-01T00:00:00Z',0,1,'ordinary');
             UPDATE jobs SET cancel_at='2026-01-01T00:00:00Z' WHERE id='q-c1';
             INSERT INTO attempts (job,n,kind,unit,boot_id,revision,dispatched_at,outcome) VALUES
             ('q-r1',1,'work','u','b',1,'2026-01-01T00:00:00Z','retryable'),
             ('q-x1',1,'work','u','b',1,'2026-01-01T00:00:00Z','retryable'),
             ('q-x1',2,'work','u','b',1,'2026-01-01T00:00:00Z','retryable'),
             ('q-x1',3,'work','u','b',1,'2026-01-01T00:00:00Z',NULL),
             ('q-a1',1,'work','u','b',1,'2026-01-01T00:00:00Z',NULL);
             INSERT INTO effects (job,n,payload_hash,receiver,keyed,state) VALUES ('q-a1',1,'h','file_task',1,'proposed');
             INSERT INTO slots VALUES ('cpu1','q-a1',1,'2026-01-01T00:00:00Z');
             INSERT INTO news (job,state,at,applied) VALUES ('q-q1','queued','2026-01-01T00:00:00Z','[]');",
        )
        .unwrap();
        drop(conn);
        mark(&part, &home, Now(1_700_000_000)).unwrap();
        let conn = Connection::open(&part).unwrap();
        let field = |id: &str, col: &str| -> Option<String> {
            conn.query_row(
                &format!("SELECT CAST({col} AS TEXT) FROM jobs WHERE id = ?1"),
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(field("q-q1", "state").as_deref(), Some("replaced"));
        assert_eq!(field("q-q1", "replaced_by").as_deref(), Some("q-q2"));
        assert_eq!(field("q-q2", "state").as_deref(), Some("queued"));
        assert!(field("q-q2", "age_deadline").is_some());
        assert_eq!(field("q-r1", "state").as_deref(), Some("queued"));
        assert_eq!(field("q-r1", "age_deadline"), None);
        assert_eq!(field("q-x1", "state").as_deref(), Some("failed"));
        assert_eq!(field("q-x1", "last_code").as_deref(), Some("lost"));
        assert_eq!(field("q-x1", "current_attempt").as_deref(), Some("5"));
        assert_eq!(field("q-c1", "state").as_deref(), Some("cancelled"));
        assert_eq!(field("q-a1", "state").as_deref(), Some("uncertain"));
        assert_eq!(field("q-a1", "restored").as_deref(), Some("1"));
        assert_eq!(field("q-a1", "restore_question").as_deref(), Some("1"));
        assert_eq!(field("q-t2", "restored").as_deref(), Some("1"));
        let outcome: Option<String> = conn
            .query_row(
                "SELECT outcome FROM attempts WHERE job='q-a1' AND n=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(outcome.as_deref(), Some("lost"));
        let effect: String = conn
            .query_row("SELECT state FROM effects WHERE job='q-a1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(effect, "unknown");
        let counts: (i64, i64) = conn
            .query_row(
                "SELECT (SELECT count(*) FROM slots), (SELECT count(*) FROM news)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0));
    }
}
