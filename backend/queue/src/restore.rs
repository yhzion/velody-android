//! Restore and going back (design 10, plan K11-K17): the lock, the backup read-only and
//! immutable, the proof that every owned unit is stopped, the marker, the aside folder,
//! the marked copy in rollback-journal mode, publication and the marker's end. Every
//! step leaves either the old folder or a marker that blocks the start with advice.
mod evidence;

use crate::config::UnitPrefix;
use crate::db::{self, DbError};
use crate::helpers;
use crate::store::rules::Now;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File, Metadata, Permissions};
use std::io::{self, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
pub(crate) const MARKER: &str = "restore-in-progress";
const PART: &str = "queue.db.part";
const PART_JOURNAL: &str = "queue.db.part-journal";
const PART_WAL: &str = "queue.db.part-wal";
const PART_SHM: &str = "queue.db.part-shm";
const PARTS: [&str; 4] = [PART, PART_JOURNAL, PART_WAL, PART_SHM];
const MOVES: [&str; 9] = [
    "queue.db",
    "queue.db-wal",
    "queue.db-shm",
    "queue.db-journal",
    PART,
    PART_JOURNAL,
    PART_WAL,
    PART_SHM,
    "work",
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
        crate::sys::report(format_args!(
            "usage: velody-queue restore backups/<file>.db"
        ));
        return 2;
    };
    match restore(arg) {
        Ok((aside, unread)) => {
            for line in unread {
                crate::sys::report(format_args!("{line}"));
            }
            crate::sys::report(format_args!(
                "restored {arg}; the earlier files are in {aside}"
            ));
            0
        }
        Err(f) => {
            crate::sys::report(format_args!("{}", f.message));
            f.code
        }
    }
}
fn restore_home() -> R<(PathBuf, bool)> {
    if let Some(home) = std::env::var_os("VELODY_QUEUE_HOME").filter(|v| !v.is_empty()) {
        return Ok((PathBuf::from(home), true));
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Fail::new(2, "no home directory for the queue"))?;
    Ok((PathBuf::from(home).join(".local/share/velody/queue"), false))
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
fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(info) => Ok(Some(info)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn regular(path: &Path) -> R<File> {
    helpers::open_record(path)?
        .ok_or_else(|| Fail::one(format!("not a regular file: {}", path.display())))
}

fn inode(info: &Metadata) -> (u64, u64) {
    (info.dev(), info.ino())
}

/// Hash exactly the bytes sent to the destination, including on the second
/// pass from the still-open, validated backup to the exclusive rollback part.
fn transfer(source: &mut File, dest: &mut impl Write) -> R<String> {
    source.rewind()?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = buf
            .get(..n)
            .ok_or_else(|| Fail::one("short read during restore"))?;
        hash.update(chunk);
        dest.write_all(chunk)?;
    }
    Ok(crate::auth::hex_encode(&hash.finalize()))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct BackupId {
    name: String,
    sha256: String,
}

#[derive(Debug)]
struct Backup {
    id: BackupId,
    file: File,
}

/// A write-ahead log or rollback journal beside the backup may hold commits the
/// main file lacks; `immutable` reads the main file alone. An empty one is no
/// evidence of any.
fn no_sidecar(path: &Path) -> R<()> {
    for suffix in ["-wal", "-journal"] {
        let beside = PathBuf::from(format!("{}{suffix}", path.display()));
        if let Some(side) = metadata(&beside)?
            && !(side.is_file() && side.len() == 0)
        {
            return Err(Fail::one(format!(
                "the backup {} has {} beside it with content ({} bytes); commits may be in it that the main file lacks. Checkpoint it into the main file first, or choose a copy made without one",
                path.display(),
                beside.display(),
                side.len()
            )));
        }
    }
    Ok(())
}
fn validate(path: &Path) -> R<Backup> {
    no_sidecar(path)?;
    let mut file = regular(path)?;
    let before = file.metadata()?;
    let bad = |e: rusqlite::Error| Fail::one(format!("not a database: {e}"));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let conn = db::connect(uri(path, "mode=ro&immutable=1")?, flags).map_err(bad)?;
    // The version needs the header alone. quick_check and every read of our own
    // need the schema parsed, which a newer one may make impossible.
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
    if !matches!(version, 1 | 2) {
        return Err(Fail::one(format!("unsupported schema {version}")));
    }
    conn.execute_batch("PRAGMA secure_delete = ON;")
        .map_err(bad)?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(bad)?;
    if check != "ok" {
        return Err(Fail::one(format!("quick_check says {check}")));
    }
    crate::store::check(&conn, version).map_err(|e| Fail::one(format!("not a database: {e}")))?;
    let sha256 = transfer(&mut file, &mut io::sink())?;
    let after = fs::symlink_metadata(path)?;
    if inode(&before) != inode(&after)
        || (before.ctime(), before.ctime_nsec()) != (after.ctime(), after.ctime_nsec())
    {
        return Err(Fail::one("backup changed during validation"));
    }
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| Fail::one("invalid backup name"))?
        .to_owned();
    Ok(Backup {
        id: BackupId { name, sha256 },
        file,
    })
}
fn call_systemctl(args: &[&str]) -> Option<Vec<u8>> {
    let mut call = Command::new("systemctl");
    call.arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::sys::capture_within(&mut call, Duration::from_secs(5))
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
    let units: Vec<Listed> = serde_json::from_slice(&listing).map_err(|error| {
        Fail::one(format!(
            "the manager's list of units of {prefix} cannot be read: {error}"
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
    let text = std::str::from_utf8(&text).map_err(|error| {
        Fail::one(format!(
            "the manager's answer about units cannot be read: {error}"
        ))
    })?;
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

/// The inventory is stable across rename (ctime is not) and across a reboot: a
/// device number is neither, so only the inode number is written. The writer
/// lock and the unit check cover the entire restore, including every resumed move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Original {
    inode: u64,
    mode: u32,
    len: u64,
    modified: (i64, i64),
}

fn original(folder: &Path, name: &str) -> R<Option<Original>> {
    let path = folder.join(name);
    let Some(info) = metadata(&path)? else {
        return Ok(None);
    };
    let expected_type = if name == "work" {
        info.is_dir()
    } else {
        info.is_file()
    };
    if !expected_type {
        return Err(Fail::one(format!(
            "unexpected file type: {}",
            path.display()
        )));
    }
    Ok(Some(Original {
        inode: info.ino(),
        mode: info.mode(),
        len: info.len(),
        modified: (info.mtime(), info.mtime_nsec()),
    }))
}

/// One complete, immutable marker. A bare name or a prefix of a longer name
/// is never authority to continue, even when that older aside exists; neither
/// is a marker of another shape, such as one that carries device numbers.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    aside: String,
    directory: u64,
    backup: BackupId,
    originals: [Option<Original>; MOVES.len()],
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

fn begin(home: &Path, backup: &BackupId, now: Now) -> R<Plan> {
    let marker = home.join(MARKER);
    if metadata(&marker)?.is_none() {
        let mut originals = [None; MOVES.len()];
        for (entry, name) in originals.iter_mut().zip(MOVES) {
            *entry = original(home, name)?;
        }
        let folder = make_aside(home, now)?;
        let aside = folder
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| Fail::one("invalid aside name"))?;
        let plan = Plan {
            aside: aside.to_owned(),
            directory: fs::symlink_metadata(&folder)?.ino(),
            backup: backup.clone(),
            originals,
        };
        let text =
            serde_json::to_string(&plan).map_err(|e| Fail::one(format!("restore marker: {e}")))?;
        let sealed = format!("{text}\n{}", crate::auth::sha256_hex(text.as_bytes()));
        if !helpers::publish(home, MARKER, sealed.as_bytes())? {
            return Err(Fail::one("restore marker already exists"));
        }
    }

    let mut file = regular(&marker)?;
    let info = file.metadata()?;
    let invalid =
        || Fail::one("incomplete or ambiguous restore marker; preserve the queue and asides");
    if info.mode() & 0o777 != 0o600 || info.len() > 16_384 {
        return Err(invalid());
    }
    let mut sealed = String::new();
    file.read_to_string(&mut sealed)?;
    let (text, checksum) = sealed.split_once('\n').ok_or_else(invalid)?;
    if crate::auth::sha256_hex(text.as_bytes()) != checksum {
        return Err(invalid());
    }
    let plan: Plan = serde_json::from_str(text)
        .map_err(|e| Fail::one(format!("invalid restore marker: {e}")))?;
    if &plan.backup != backup {
        return Err(Fail::one(format!(
            "restore interrupted; supply the original backups/{} unchanged",
            plan.backup.name
        )));
    }
    if crate::keep::aside_stamp(&plan.aside).is_none() {
        return Err(invalid());
    }
    // The marker and the aside lie in one folder, so they share a device
    // whichever number it has after a reboot.
    let aside = fs::symlink_metadata(home.join(&plan.aside))?;
    if !aside.is_dir()
        || aside.ino() != plan.directory
        || aside.dev() != info.dev()
        || aside.mode() & 0o777 != 0o700
        || aside.uid() != info.uid()
    {
        return Err(invalid());
    }
    // A kill between link and unlink in helpers::publish leaves a second
    // name for this same inode. Never rewrite the marker to resume.
    let candidate = home.join(format!("{MARKER}.part"));
    if let Some(left) = metadata(&candidate)? {
        if inode(&left) != inode(&info) {
            return Err(invalid());
        }
        fs::remove_file(candidate)?;
    }
    file.sync_all()?;
    helpers::sync_dir(home)?;
    Ok(plan)
}

fn require_absent(path: &Path) -> R<()> {
    if metadata(path)?.is_some() {
        return Err(Fail::one(format!("restore collision: {}", path.display())));
    }
    Ok(())
}

/// The private scratch directory is also the durable boundary between
/// moving originals and creating new files bearing some of the same names.
fn move_old(home: &Path, plan: &Plan) -> R<PathBuf> {
    let aside = home.join(&plan.aside);
    let scratch = aside.join(".restore");
    let copying = match metadata(&scratch)? {
        None => false,
        Some(m) if m.is_dir() && m.mode() & 0o777 == 0o700 => true,
        Some(_) => return Err(Fail::one("invalid restore scratch folder")),
    };
    // Verify the whole split before moving anything else. During the moves,
    // each original must exist on exactly one side, including the WAL and work.
    let mut pending = Vec::new();
    for (name, expected) in MOVES.into_iter().zip(plan.originals) {
        let moved = original(&aside, name)?;
        if !copying && moved.is_none() && expected.is_some() && original(home, name)? == expected {
            pending.push(name);
            continue;
        }
        if moved != expected {
            return Err(Fail::one(format!(
                "missing or changed restore evidence: {name}"
            )));
        }
        if !copying || (name != "queue.db" && !PARTS.contains(&name)) {
            require_absent(&home.join(name))?;
        }
    }
    for name in pending {
        let dest = aside.join(name);
        require_absent(&dest)?;
        crate::sys::rename_file(home.join(name), dest)?;
    }
    helpers::sync_dir(home)?;
    helpers::sync_dir(&aside)?;
    if !copying {
        fs::DirBuilder::new().mode(0o700).create(&scratch)?;
    }
    helpers::sync_dir(&aside)?;
    Ok(scratch)
}

/// A partial copy has no publication receipt. Keep it apart from both the
/// originals and the next attempt; in particular, never replay its journal.
fn set_aside_partial(home: &Path, scratch: &Path) -> R<()> {
    let mut left = Vec::new();
    for name in PARTS {
        if original(home, name)?.is_some() {
            left.push(name);
        }
    }
    if left.is_empty() {
        return Ok(());
    }
    for n in 0..10_000u32 {
        let dir = scratch.join(format!("unfinished-{n}"));
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
        helpers::sync_dir(scratch)?;
        for name in left {
            let dest = dir.join(name);
            require_absent(&dest)?;
            crate::sys::rename_file(home.join(name), dest)?;
        }
        return Ok(());
    }
    Err(Fail::one("no free folder for interrupted copy"))
}

fn part_num(conn: &Connection, key: &str) -> R<i64> {
    let text: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?;
    match text {
        None => Ok(0),
        Some(t) => t
            .parse()
            .map_err(|error| Fail::one(format!("meta.{key} is no number: {error}"))),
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
fn mark(part: &Path, floors: &evidence::Floors, now: Now) -> R<()> {
    let mut conn = crate::db::connect(part, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(1))?;
    conn.execute_batch("PRAGMA secure_delete = ON;")?;
    let journal: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
    if journal != "delete" {
        return Err(Fail::one("cannot mark the restored copy in rollback mode"));
    }
    conn.execute_batch("PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;")?;
    db::migrate(&mut conn).map_err(|e| Fail::one(format!("restore migration: {e}")))?;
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
    let news_top =
        news_top.max(tx.query_row("SELECT coalesce(max(seq), 0) FROM news", [], |r| r.get(0))?);
    tx.execute("DELETE FROM news", [])?;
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
            .max(floors.attempts.get(&j.id).copied().unwrap_or(0))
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

enum Phase {
    Copy,
    Rename,
    Published,
}

/// An empty directory is an atomic, no-replace receipt: there is no interval
/// where a short write could pass for a finished copy. Its name identifies the
/// synced inode and contents on either side of the publication rename; the
/// inode number alone, since a device number may differ after a reboot.
fn receipt(path: &Path) -> R<String> {
    let mut file = regular(path)?;
    let info = file.metadata()?;
    if info.mode() & 0o777 != 0o600 || info.nlink() != 1 {
        return Err(Fail::one("not a private restored file"));
    }
    let digest = transfer(&mut file, &mut io::sink())?;
    Ok(format!("ready-{}-{digest}", info.ino()))
}

fn phase(home: &Path, scratch: &Path) -> R<Phase> {
    let mut ready = None;
    for entry in fs::read_dir(scratch)? {
        let entry = entry?;
        if entry.file_name().as_bytes().starts_with(b"ready-")
            && (!entry.file_type()?.is_dir() || ready.replace(entry.file_name()).is_some())
        {
            return Err(Fail::one("ambiguous restore publication"));
        }
    }
    let live = home.join("queue.db");
    let part = home.join(PART);
    let Some(ready) = ready else {
        require_absent(&live)?;
        return Ok(Phase::Copy);
    };
    let (path, phase) = if metadata(&live)?.is_some() {
        require_absent(&part)?;
        (live, Phase::Published)
    } else {
        (part, Phase::Rename)
    };
    for name in PARTS.into_iter().skip(1) {
        require_absent(&home.join(name))?;
    }
    if ready.as_os_str() != OsStr::new(&receipt(&path)?) {
        return Err(Fail::one("restored database changed after marking"));
    }
    // A previous process may have died at the receipt's own directory sync.
    helpers::sync_dir(scratch)?;
    Ok(phase)
}

/// Copies, marks and checks the part. The lines name what was not taken from
/// the asides.
fn build(home: &Path, scratch: &Path, backup: &mut Backup, now: Now) -> R<Vec<String>> {
    set_aside_partial(home, scratch)?;
    evidence::clean(scratch)?;
    let part = home.join(PART);
    let mut dst = helpers::create_private(&part)?;
    if transfer(&mut backup.file, &mut dst)? != backup.id.sha256 {
        return Err(Fail::one("backup changed during restore"));
    }
    dst.sync_all()?;
    drop(dst);
    let floors = evidence::collect(home, scratch)?;
    mark(&part, &floors, now)?;
    {
        // The service degrades on a file it cannot read (4.6): refuse while the
        // part is private, before the receipt.
        let checked = db::connect(&part, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        crate::store::check(&checked, db::SCHEMA_VERSION).map_err(|e| {
            Fail::one(format!(
                "the restored copy is not a database the service can read: {e}"
            ))
        })?;
    }
    for name in PARTS.into_iter().skip(1) {
        require_absent(&home.join(name))?;
    }
    regular(&part)?.sync_all()?;
    helpers::sync_dir(home)?;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(scratch.join(receipt(&part)?))?;
    helpers::sync_dir(scratch)?;
    Ok(floors.unread)
}

/// The aside's name and one line for every value not taken from the asides.
fn restore_data(home: &Path, backup: &mut Backup, now: Now) -> R<(String, Vec<String>)> {
    let plan = begin(home, &backup.id, now)?;
    let scratch = move_old(home, &plan)?;
    let state = phase(home, &scratch)?;
    let unread = if matches!(state, Phase::Copy) {
        build(home, &scratch, backup, now)?
    } else {
        Vec::new()
    };
    if !matches!(state, Phase::Published) {
        let live = home.join("queue.db");
        require_absent(&live)?;
        crate::sys::rename_file(home.join(PART), live)?;
    }
    helpers::sync_dir(home)?;
    fs::remove_file(home.join(MARKER))?;
    helpers::sync_dir(home)?;
    Ok((plan.aside, unread))
}

fn restore(arg: &str) -> R<(String, Vec<String>)> {
    if !valid_arg(arg) {
        return Err(Fail::new(
            2,
            format!("usage: velody-queue restore backups/<file>.db, not {arg}"),
        ));
    }
    let (home, own_home) = restore_home()?;
    let prefix = UnitPrefix::from_env().map_err(|e| Fail::new(2, e.to_string()))?;
    prefix
        .check_own_home(own_home)
        .map_err(|e| Fail::new(2, e.to_string()))?;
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
        DbError::Corrupt(_)
        | DbError::Sqlite(_)
        | DbError::Io(..)
        | DbError::FutureSchema(..)
        | DbError::Symlink(_)
        | DbError::Marker(_)
        | DbError::NoBackupName(_)
        | DbError::CopyRefused(_)
        | DbError::Store(_) => Fail::new(2, format!("queue.lock in {}: {e}", home.display())),
    })?;
    let mut checked = validate(&backup)?;
    units_stopped(prefix.as_str())?;
    restore_data(&home, &mut checked, Now::take())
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

    fn current_file(path: &Path) -> Connection {
        let mut conn = crate::db::connect_default(path).unwrap();
        db::migrate(&mut conn).unwrap();
        conn
    }

    #[test]
    fn mark_floors_counters_and_attempts_from_asides() {
        let folder = helpers::test_folder("restore-mark");
        let home = folder.join("home");
        fs::create_dir(&home).unwrap();
        let aside = home.join("aside-20260101-000000-0");
        fs::create_dir(&aside).unwrap();
        let db = aside.join("queue.db");
        let conn = current_file(&db);
        conn.execute_batch(
            "UPDATE meta SET value = '9' WHERE key = 'order_no';
             UPDATE meta SET value = '3' WHERE key = 'gap_seq';
             INSERT INTO sqlite_sequence (name, seq) VALUES ('news', 11);
             INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
             VALUES ('q-row',1,1,'podcast',0,'{}','T','d','m','[]','queued',1,1,'2026-01-01T00:00:00Z',0,6,'ordinary');
             INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
             VALUES ('q-att',2,2,'podcast',0,'{}','T','d','m2','[]','queued',1,1,'2026-01-01T00:00:00Z',0,1,'ordinary');
             INSERT INTO attempts (job,n,kind,unit,boot_id,revision,dispatched_at,outcome)
             VALUES ('q-att',8,'work','u','b',1,'2026-01-01T00:00:00Z','success');",
        )
        .unwrap();
        drop(conn);
        fs::create_dir_all(aside.join("work/q-folder/a5")).unwrap();
        let part = home.join(PART);
        let conn = current_file(&part);
        conn.execute_batch(
            "UPDATE meta SET value = '7' WHERE key = 'order_no';
             INSERT INTO meta VALUES ('episode_id', 'velody-pod-old');
             INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
             VALUES ('q-row',1,1,'podcast',0,'{}','T','d','m','[]','queued',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary'),
                    ('q-att',2,2,'podcast',0,'{}','T','d','m2','[]','queued',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary'),
                    ('q-folder',3,3,'podcast',0,'{}','T','d','m3','[]','queued',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary');",
        )
        .unwrap();
        drop(conn);
        mark(
            &part,
            &evidence::collect(&home, &aside).unwrap(),
            Now(1_700_000_000),
        )
        .unwrap();
        let conn = crate::db::connect_default(&part).unwrap();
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
        for (id, want) in [("q-row", 6), ("q-att", 8), ("q-folder", 5)] {
            assert_eq!(
                num(&format!(
                    "SELECT current_attempt FROM jobs WHERE id = '{id}'"
                )),
                want,
                "{id}"
            );
        }
    }

    fn wal_file(path: &Path, order_no: i64, gap_seq: i64, news_seq: i64) {
        let conn = current_file(path);
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
             VALUES ('q-wal',1,1,'podcast',0,'{}','T','d','m','[]','queued',1,1,'2026-01-01T00:00:00Z',0,7,'ordinary');",
        ).unwrap();
        conn.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'order_no'",
            [order_no.to_string()],
        )
        .unwrap();
        conn.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'gap_seq'",
            [gap_seq.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sqlite_sequence (name, seq) VALUES ('news', ?1)",
            [news_seq],
        )
        .unwrap();
        drop(conn);
    }

    fn backup_file(home: &Path, order: i64) -> PathBuf {
        let backups = home.join("backups");
        fs::create_dir_all(&backups).unwrap();
        let path = backups.join(format!("copy-{order}.db"));
        let conn = current_file(&path);
        conn.execute(
            "UPDATE meta SET value=?1 WHERE key='order_no'",
            [order.to_string()],
        )
        .unwrap();
        conn.execute_batch(
            "UPDATE meta SET value='6' WHERE key='gap_seq';
             INSERT INTO sqlite_sequence (name, seq) VALUES ('news', 6);
             INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
             VALUES ('q-wal',1,1,'podcast',0,'{}','T','d','m','[]','queued',1,1,'2026-01-01T00:00:00Z',0,1,'ordinary');",
        ).unwrap();
        path
    }

    fn digest(path: &Path) -> String {
        crate::auth::sha256_hex(&fs::read(path).unwrap())
    }

    const WHEN: Now = Now(1_700_000_000);

    fn resume(home: &Path, path: &Path) -> R<(String, Vec<String>)> {
        restore_data(home, &mut validate(path)?, WHEN)
    }

    #[test]
    fn two_kills_at_every_move_keep_one_aside_and_wal_only_floors() {
        for k in 0..=MOVES.len() {
            let home = helpers::test_folder("restore-move");
            let backup = backup_file(&home, 5);
            wal_file(&home.join("queue.db"), 90, 80, 100);
            // A stale SHM makes accidental in-place WAL recovery observable.
            crate::sys::write_file(home.join("queue.db-shm"), b"stale index").unwrap();
            fs::create_dir_all(home.join("work/q-wal/a1")).unwrap();
            crate::sys::write_file(home.join("work/q-wal/a1/order.json"), b"original work")
                .unwrap();
            for name in PARTS {
                crate::sys::write_file(home.join(name), name).unwrap();
            }
            let existing: Vec<_> = MOVES
                .into_iter()
                .filter(|n| home.join(n).exists())
                .collect();
            let hashes: Vec<_> = existing
                .iter()
                .copied()
                .filter(|n| *n != "work")
                .chain(["work/q-wal/a1/order.json"])
                .map(|n| (n, digest(&home.join(n))))
                .collect();
            let plan = begin(&home, &validate(&backup).unwrap().id, WHEN).unwrap();
            let aside = home.join(&plan.aside);
            let marker = home.join(MARKER);
            let sealed = digest(&marker);
            // Inode and content alone would miss truncation followed by a
            // rewrite of the very same bytes. A sync must not reset mtime.
            let marker_file = regular(&marker).unwrap();
            marker_file.set_modified(std::time::UNIX_EPOCH).unwrap();
            let id = inode(&marker_file.metadata().unwrap());
            drop(marker_file);
            for name in existing.iter().take(k) {
                crate::sys::rename_file(home.join(name), aside.join(name)).unwrap();
            }
            // First interruption can leave the DB in the aside and its WAL
            // at home. Second interruption is at the resumed marker sync.
            let again = begin(&home, &validate(&backup).unwrap().id, Now(1_700_000_099)).unwrap();
            assert_eq!(again.aside, plan.aside);
            assert_eq!(
                (digest(&marker), inode(&fs::metadata(&marker).unwrap())),
                (sealed, id)
            );
            assert_eq!(
                fs::metadata(&marker).unwrap().modified().unwrap(),
                std::time::UNIX_EPOCH
            );
            assert_eq!(resume(&home, &backup).unwrap().0, plan.aside);
            assert_eq!(
                fs::read_dir(&home)
                    .unwrap()
                    .map(Result::unwrap)
                    .filter(|e| e.file_name().as_bytes().starts_with(b"aside-"))
                    .count(),
                1
            );
            assert!(!marker.exists(), "step {k}");
            for (name, expected) in hashes {
                assert_eq!(digest(&aside.join(name)), expected, "step {k}: {name}");
            }
            let conn = db::connect_default(home.join("queue.db")).unwrap();
            let (attempt, news): (i64, i64) = conn.query_row(
                "SELECT current_attempt, (SELECT seq FROM sqlite_sequence WHERE name='news') FROM jobs WHERE id='q-wal'",
                [], |r| Ok((r.get(0)?, r.get(1)?)),
            ).unwrap();
            assert_eq!(
                (
                    part_num(&conn, "order_no").unwrap(),
                    attempt,
                    part_num(&conn, "gap_seq").unwrap(),
                    news
                ),
                (90, 7, 100, 100),
                "step {k}"
            );
        }
    }

    #[test]
    fn changed_backup_cannot_replace_a_committed_part_or_publication() {
        for published in [false, true] {
            let home = helpers::test_folder("restore-published");
            let a = backup_file(&home, 90);
            let b = backup_file(&home, 5);
            let original = fs::read(&a).unwrap();
            let live = home.join("queue.db");
            crate::sys::write_file(&live, b"damaged original").unwrap();
            let mut checked = validate(&a).unwrap();
            let plan = begin(&home, &checked.id, WHEN).unwrap();
            let scratch = move_old(&home, &plan).unwrap();
            build(&home, &scratch, &mut checked, WHEN).unwrap();
            drop(checked);
            let path = if published {
                crate::sys::rename_file(home.join(PART), &live).unwrap();
                live.clone()
            } else {
                home.join(PART)
            };
            let committed = digest(&path);
            let marker = digest(&home.join(MARKER));
            assert_eq!(resume(&home, &b).unwrap_err().code, 1);
            crate::sys::write_file(&a, fs::read(&b).unwrap()).unwrap();
            assert_eq!(resume(&home, &a).unwrap_err().code, 1);
            assert_eq!(digest(&path), committed);
            assert_eq!(digest(&home.join(MARKER)), marker);
            assert_eq!(
                fs::read(home.join(&plan.aside).join("queue.db")).unwrap(),
                b"damaged original"
            );
            crate::sys::write_file(&a, original).unwrap();
            // With the correct backup, changing the ready file itself is
            // still a refusal, before or after its publication rename.
            let bytes = fs::read(&path).unwrap();
            crate::sys::write_file(&path, b"not the marked copy").unwrap();
            assert_eq!(resume(&home, &a).unwrap_err().code, 1);
            assert_eq!(fs::read(&path).unwrap(), b"not the marked copy");
            assert_eq!(digest(&home.join(MARKER)), marker);
            crate::sys::write_file(&path, bytes).unwrap();
            assert_eq!(resume(&home, &a).unwrap().0, plan.aside);
            assert_eq!(digest(&live), committed);
            assert_eq!(
                part_num(&db::connect_default(live).unwrap(), "order_no").unwrap(),
                90
            );
        }
    }

    #[test]
    fn interrupted_retry_never_replays_or_overwrites_the_old_part_family() {
        let home = helpers::test_folder("restore-retry-scratch");
        let backup = backup_file(&home, 5);
        for name in PARTS {
            crate::sys::write_file(home.join(name), format!("old {name}")).unwrap();
        }
        let plan = begin(&home, &validate(&backup).unwrap().id, WHEN).unwrap();
        let scratch = move_old(&home, &plan).unwrap();
        for name in PARTS {
            crate::sys::write_file(home.join(name), format!("partial {name}")).unwrap();
        }
        // Interrupt once after a short copy, again while setting it aside.
        let first = scratch.join("unfinished-0");
        helpers::make_dir(&first).unwrap();
        crate::sys::rename_file(home.join(PART), first.join(PART)).unwrap();
        assert_eq!(resume(&home, &backup).unwrap().0, plan.aside);
        for name in PARTS {
            assert!(!home.join(name).exists());
            assert_eq!(
                fs::read_to_string(home.join(&plan.aside).join(name)).unwrap(),
                format!("old {name}")
            );
        }
        assert_eq!(
            fs::read(first.join(PART)).unwrap(),
            b"partial queue.db.part"
        );
        let conn = db::connect_default(home.join("queue.db")).unwrap();
        assert_eq!(part_num(&conn, "restore_pending").unwrap(), 1);
        assert_eq!(part_num(&conn, "order_no").unwrap(), 5);
    }

    #[test]
    fn torn_marker_and_conflicting_destinations_never_discard_originals() {
        let home = helpers::test_folder("restore-torn");
        let backup = backup_file(&home, 5);
        for _ in 0..10 {
            make_aside(&home, WHEN).unwrap();
        }
        let live = home.join("queue.db");
        crate::sys::write_file(&live, b"original").unwrap();
        fs::create_dir(home.join("work")).unwrap();
        crate::sys::write_file(home.join("work/job"), b"work").unwrap();
        let plan = begin(&home, &validate(&backup).unwrap().id, WHEN).unwrap();
        let marker = home.join(MARKER);
        let good = fs::read(&marker).unwrap();
        let prefix = plan.aside.strip_suffix('0').unwrap();
        assert!(home.join(prefix).is_dir());
        for torn in [
            b"".as_slice(),
            prefix.as_bytes(),
            good.split_last().unwrap().1,
        ] {
            crate::sys::write_file(&marker, torn).unwrap();
            assert_eq!(resume(&home, &backup).unwrap_err().code, 1);
            assert_eq!(fs::read(&marker).unwrap(), torn);
            assert_eq!(fs::read(&live).unwrap(), b"original");
        }
        crate::sys::write_file(&marker, good).unwrap();
        let aside = home.join(&plan.aside);
        let displaced = home.join("displaced");
        crate::sys::rename_file(&aside, &displaced).unwrap();
        helpers::make_dir(&aside).unwrap();
        assert_eq!(resume(&home, &backup).unwrap_err().code, 1);
        assert_eq!(fs::read(&live).unwrap(), b"original");
        fs::remove_dir(&aside).unwrap();
        crate::sys::rename_file(&displaced, &aside).unwrap();
        fs::create_dir(aside.join("work")).unwrap();
        crate::sys::write_file(aside.join("work/job"), b"different").unwrap();
        assert_eq!(resume(&home, &backup).unwrap_err().code, 1);
        assert_eq!(fs::read(&live).unwrap(), b"original");
        assert_eq!(fs::read(home.join("work/job")).unwrap(), b"work");
        assert_eq!(fs::read(aside.join("work/job")).unwrap(), b"different");
    }

    #[test]
    fn unreadable_wal_is_not_a_license_to_ignore_it() {
        let home = helpers::test_folder("restore-evidence");
        let backup = backup_file(&home, 5);
        let older = make_aside(&home, WHEN).unwrap();
        wal_file(&older.join("queue.db"), 90, 120, 100);
        let wal = older.join("queue.db-wal");
        let saved = older.join("saved");
        crate::sys::rename_file(&wal, &saved).unwrap();
        fs::create_dir(&wal).unwrap();
        crate::sys::write_file(home.join("queue.db"), b"damaged").unwrap();
        fs::create_dir_all(home.join("work/q-wal/a8")).unwrap();
        assert_eq!(resume(&home, &backup).unwrap_err().code, 1);
        assert!(home.join(MARKER).exists());
        fs::remove_dir(&wal).unwrap();
        crate::sys::rename_file(&saved, &wal).unwrap();
        resume(&home, &backup).unwrap();
        let conn = db::connect_default(home.join("queue.db")).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT current_attempt FROM jobs WHERE id='q-wal'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            (
                n,
                part_num(&conn, "order_no").unwrap(),
                part_num(&conn, "gap_seq").unwrap()
            ),
            (8, 90, 120)
        );
    }

    #[test]
    fn only_the_part_of_a_supported_backup_is_migrated() {
        let home = helpers::test_folder("restore-legacy");
        let path = home.join("legacy.db");
        let conn = db::connect_default(&path).unwrap();
        conn.execute_batch("PRAGMA user_version = 0;").unwrap();
        drop(conn);
        assert_eq!(validate(&path).unwrap_err().code, 1);
        let conn = db::connect_default(&path).unwrap();
        conn.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL); INSERT INTO meta VALUES('order_no','7'); PRAGMA user_version=1;").unwrap();
        drop(conn);
        let before = digest(&path);
        resume(&home, &path).unwrap();
        assert_eq!(digest(&path), before);
        let conn = db::connect_default(home.join("queue.db")).unwrap();
        assert_eq!(part_num(&conn, "order_no").unwrap(), 7);
        assert_eq!(part_num(&conn, "restore_pending").unwrap(), 1);
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn validation_reads_rows_and_meta_like_the_service() {
        let folder = helpers::test_folder("restore-validate");
        let good = folder.join("good.db");
        drop(current_file(&good));
        validate(&good).unwrap();
        let bad_json = folder.join("bad-json.db");
        let conn = current_file(&bad_json);
        conn.execute_batch(
            "INSERT INTO jobs (id,seq,order_no,kind,strict,request,title,device,match_key,replaces,state,version,revision,admitted_at,never_ran,current_attempt,result_state)
             VALUES ('q-1',1,1,'podcast',0,'NOT-JSON','T','d','m','[]','queued',1,1,'2026-01-01T00:00:00Z',0,0,'ordinary');",
        )
        .unwrap();
        drop(conn);
        assert!(validate(&bad_json).is_err(), "a request that is no JSON");
        let bad_meta = folder.join("bad-meta.db");
        let conn = current_file(&bad_meta);
        conn.execute(
            "UPDATE meta SET value = 'not-a-number' WHERE key = 'order_no'",
            [],
        )
        .unwrap();
        drop(conn);
        assert!(validate(&bad_meta).is_err(), "meta.order_no is no number");
    }

    #[test]
    fn mark_brings_every_unfinished_state_to_section_ten() {
        let folder = helpers::test_folder("restore-jobs");
        let home = folder.join("home");
        fs::create_dir(&home).unwrap();
        let aside = home.join("aside-20260101-000000-0");
        fs::create_dir_all(aside.join("work/q-x1/a5")).unwrap();
        let part = home.join(PART);
        let conn = current_file(&part);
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
        mark(
            &part,
            &evidence::collect(&home, &aside).unwrap(),
            Now(1_700_000_000),
        )
        .unwrap();
        let conn = crate::db::connect_default(&part).unwrap();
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

    fn damage(path: &Path, statements: &str) {
        db::connect_default(path)
            .unwrap()
            .execute_batch(statements)
            .unwrap();
    }

    /// The restored order number, gap, news high-water and attempt of `q-wal`.
    fn restored(home: &Path) -> (i64, i64, i64, i64) {
        let conn = db::connect_default(home.join("queue.db")).unwrap();
        let news: i64 = conn
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'news'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let attempt: i64 = conn
            .query_row(
                "SELECT current_attempt FROM jobs WHERE id = 'q-wal'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        (
            part_num(&conn, "order_no").unwrap(),
            part_num(&conn, "gap_seq").unwrap(),
            news,
            attempt,
        )
    }

    #[test]
    fn an_unreadable_value_costs_itself_and_not_the_restore() {
        fn text_attempt(live: &Path) {
            damage(
                live,
                "UPDATE jobs SET current_attempt = 'abc' WHERE id = 'q-wal'",
            );
        }
        fn foreign_jobs(live: &Path) {
            damage(live, "DROP TABLE jobs; CREATE TABLE jobs(x)");
        }
        fn big_folder(live: &Path) {
            fs::create_dir_all(
                live.with_file_name("work")
                    .join("q-wal/a99999999999999999999"),
            )
            .unwrap();
        }
        for (name, harm, named, attempt) in [
            (
                "text in an INTEGER column",
                text_attempt as fn(&Path),
                "jobs.current_attempt: row 0 (q-wal)",
                3,
            ),
            (
                "a foreign jobs table",
                foreign_jobs,
                "jobs.current_attempt: no such column: id",
                3,
            ),
            (
                "an oversized attempt folder",
                big_folder,
                "work/q-wal: attempt folder a99999999999999999999",
                7,
            ),
        ] {
            let home = helpers::test_folder("restore-unreadable");
            let backup = backup_file(&home, 5);
            let live = home.join("queue.db");
            wal_file(&live, 90, 80, 100);
            harm(&live);
            fs::create_dir_all(home.join("work/q-wal/a3")).unwrap();
            // Twice: the second restore reads the same asides again.
            for _ in 0..2 {
                let (_, unread) = resume(&home, &backup).unwrap();
                assert!(
                    unread.iter().any(|line| line.contains(named)),
                    "{name}: {unread:?}"
                );
                assert_eq!(restored(&home), (90, 100, 100, attempt), "{name}");
            }
        }
    }

    #[test]
    fn a_fault_elsewhere_does_not_cost_the_counters_that_read() {
        fn check_violation(live: &Path) {
            damage(
                live,
                "PRAGMA ignore_check_constraints = ON; UPDATE jobs SET state = 'bogus' WHERE id = 'q-wal'",
            );
        }
        fn lost_page(live: &Path) {
            use std::os::unix::fs::FileExt;
            let conn = db::connect_default(live).unwrap();
            conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .unwrap();
            let sql = "SELECT rootpage, page_size FROM sqlite_schema, pragma_page_size
                WHERE name = 'jobs'";
            let (page, size): (u32, u32) = conn
                .query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            drop(conn);
            let at = u64::from(page)
                .saturating_sub(1)
                .saturating_mul(u64::from(size));
            let junk = vec![0xff; usize::try_from(size).unwrap()];
            let file = fs::OpenOptions::new().write(true).open(live).unwrap();
            file.write_all_at(&junk, at).unwrap();
        }
        // Only the page of the jobs held the attempt; every other counter still reads.
        for (name, harm, named, attempt) in [
            ("a CHECK violation", check_violation as fn(&Path), None, 7),
            ("an unreadable page", lost_page, Some(": jobs."), 1),
        ] {
            let home = helpers::test_folder("restore-damaged");
            let backup = backup_file(&home, 5);
            let live = home.join("queue.db");
            wal_file(&live, 90, 80, 100);
            harm(&live);
            let (_, unread) = resume(&home, &backup).unwrap();
            assert_eq!(restored(&home), (90, 100, 100, attempt), "{name}");
            match named {
                None => assert!(unread.is_empty(), "{name}: {unread:?}"),
                Some(named) => assert!(
                    !unread.is_empty() && unread.iter().all(|line| line.contains(named)),
                    "{name}: {unread:?}"
                ),
            }
        }
    }

    #[test]
    fn floors_the_service_would_refuse_are_not_taken_and_the_part_is_checked() {
        fn order_at_its_end(live: &Path) {
            damage(
                live,
                "UPDATE meta SET value = '9223372036854775807' WHERE key = 'order_no'",
            );
        }
        fn news_at_its_end(live: &Path) {
            damage(
                live,
                "UPDATE sqlite_sequence SET seq = 9223372036854775807 WHERE name = 'news'",
            );
        }
        fn folder_at_its_end(live: &Path) {
            fs::create_dir_all(
                live.with_file_name("work")
                    .join("q-wal/a9223372036854775807"),
            )
            .unwrap();
        }
        for (name, harm, named, want) in [
            (
                "meta.order_no at its end",
                order_at_its_end as fn(&Path),
                "meta.order_no: \"9223372036854775807\" is at its end",
                (5, 100, 100),
            ),
            (
                "news at its end",
                news_at_its_end,
                "sqlite_sequence.news: 9223372036854775807 is at its end",
                (90, 80, 80),
            ),
            (
                "an attempt folder at its end",
                folder_at_its_end,
                "attempt folder a9223372036854775807 is at its end",
                (90, 100, 100),
            ),
        ] {
            let home = helpers::test_folder("restore-floors");
            let backup = backup_file(&home, 5);
            let live = home.join("queue.db");
            wal_file(&live, 90, 80, 100);
            harm(&live);
            let (_, unread) = resume(&home, &backup).unwrap();
            assert!(
                unread.iter().any(|line| line.contains(named)),
                "{name}: {unread:?}"
            );
            let db::Database::Ready(_) = db::open_database(&live, &home.join("backups")).unwrap()
            else {
                panic!("{name}: the service would refuse the restored file");
            };
            assert_eq!(restored(&home), (want.0, want.1, want.2, 7), "{name}");
        }
        // A part the service would refuse gets no receipt and is not published.
        let home = helpers::test_folder("restore-checked");
        let backup = backup_file(&home, 5);
        damage(
            &backup,
            "UPDATE jobs SET version = 9223372036854775806 WHERE id = 'q-wal'",
        );
        let mut checked = validate(&backup).unwrap();
        let plan = begin(&home, &checked.id, WHEN).unwrap();
        let scratch = move_old(&home, &plan).unwrap();
        let refused = build(&home, &scratch, &mut checked, WHEN).unwrap_err();
        assert_eq!(refused.code, 1, "{}", refused.message);
        assert!(
            !fs::read_dir(&scratch)
                .unwrap()
                .map(Result::unwrap)
                .any(|e| e.file_name().as_bytes().starts_with(b"ready-")),
            "a receipt was written for a part the service refuses"
        );
        assert!(!home.join("queue.db").exists());
    }

    #[test]
    fn a_resume_needs_inode_numbers_not_device_numbers() {
        #[derive(Deserialize)]
        struct Shape {
            directory: u64,
            originals: Vec<Option<Original>>,
        }
        let home = helpers::test_folder("restore-devices");
        let backup = backup_file(&home, 5);
        let live = home.join("queue.db");
        crate::sys::write_file(&live, b"damaged original").unwrap();
        let plan = begin(&home, &validate(&backup).unwrap().id, WHEN).unwrap();
        let marker = home.join(MARKER);
        let sealed = fs::read_to_string(&marker).unwrap();
        let text = sealed.split_once('\n').map(|(text, _)| text).unwrap();
        // A device number is not stable across a reboot (crash table 64).
        let shape: Shape = serde_json::from_str(text).unwrap();
        let aside = fs::symlink_metadata(home.join(&plan.aside)).unwrap();
        let original = fs::symlink_metadata(&live).unwrap();
        assert_eq!(
            shape.directory,
            aside.ino(),
            "the aside is named by inode number alone"
        );
        assert_eq!(
            shape.originals.first(),
            Some(&Some(Original {
                inode: original.ino(),
                mode: original.mode(),
                len: original.len(),
                modified: (original.mtime(), original.mtime_nsec()),
            })),
            "the originals are named by inode number alone"
        );
        // A marker that carries device numbers was written by no release: it
        // is refused and left as it is.
        let with_devices = serde_json::json!({
            "aside": plan.aside,
            "directory": [aside.dev(), aside.ino()],
            "backup": serde_json::to_value(&plan.backup).unwrap(),
            "originals": plan
                .originals
                .iter()
                .map(|entry| entry.map(|entry| serde_json::json!({
                    "inode": [original.dev(), entry.inode],
                    "mode": entry.mode,
                    "len": entry.len,
                    "modified": entry.modified,
                })))
                .collect::<Vec<_>>(),
        })
        .to_string();
        let other = format!(
            "{with_devices}\n{}",
            crate::auth::sha256_hex(with_devices.as_bytes())
        );
        crate::sys::write_file(&marker, &other).unwrap();
        assert_eq!(resume(&home, &backup).unwrap_err().code, 1);
        assert_eq!(fs::read_to_string(&marker).unwrap(), other);
        assert_eq!(fs::read(&live).unwrap(), b"damaged original");
        assert!(!home.join(&plan.aside).join("queue.db").exists());
        // The receipt is named the same way.
        crate::sys::write_file(&marker, &sealed).unwrap();
        let mut checked = validate(&backup).unwrap();
        let scratch = move_old(&home, &plan).unwrap();
        build(&home, &scratch, &mut checked, WHEN).unwrap();
        drop(checked);
        let part = fs::symlink_metadata(home.join(PART)).unwrap();
        let ready = fs::read_dir(&scratch)
            .unwrap()
            .map(Result::unwrap)
            .map(|e| e.file_name())
            .find(|name| name.as_bytes().starts_with(b"ready-"))
            .expect("the receipt");
        let ready: String = ready.to_str().unwrap().to_owned();
        let mut fields = ready.split('-');
        assert_eq!(
            (
                fields.next(),
                fields.next(),
                fields.next().is_some_and(|d| d.len() == 64),
                fields.next()
            ),
            (
                Some("ready"),
                Some(part.ino().to_string().as_str()),
                true,
                None
            ),
            "the receipt is named by inode number and contents, without a device number"
        );
        let with_device = scratch.join(format!(
            "ready-{}-{}",
            part.dev(),
            ready.strip_prefix("ready-").unwrap()
        ));
        crate::sys::rename_file(scratch.join(&ready), &with_device).unwrap();
        assert_eq!(resume(&home, &backup).unwrap_err().code, 1);
        assert_eq!(digest(&marker), crate::auth::sha256_hex(sealed.as_bytes()));
        assert!(!live.exists());
        crate::sys::rename_file(&with_device, scratch.join(&ready)).unwrap();
        assert_eq!(resume(&home, &backup).unwrap().0, plan.aside);
    }

    #[test]
    fn a_newer_backup_is_named_before_its_schema_is_read_and_a_sidecar_is_refused() {
        let folder = helpers::test_folder("restore-validate-more");
        let future = folder.join("future.db");
        let conn = current_file(&future);
        conn.execute_batch(
            "PRAGMA writable_schema = ON; UPDATE sqlite_schema SET sql = 'CREATE TABLE' WHERE name = 'meta'; PRAGMA user_version = 3;",
        )
        .unwrap();
        drop(conn);
        assert!(
            db::connect_default(&future)
                .unwrap()
                .prepare("SELECT 1 FROM meta")
                .is_err(),
            "the fixture's schema cannot be parsed"
        );
        assert_eq!(validate(&future).unwrap_err().code, 3);
        let good = folder.join("good.db");
        drop(current_file(&good));
        let sidecar = PathBuf::from(format!("{}-wal", good.display()));
        crate::sys::write_file(&sidecar, b"").unwrap();
        validate(&good).unwrap();
        crate::sys::write_file(&sidecar, b"frames").unwrap();
        let refused = validate(&good).unwrap_err();
        assert_eq!(refused.code, 1);
        assert!(
            refused.message.contains("good.db-wal"),
            "{}",
            refused.message
        );
    }
}
