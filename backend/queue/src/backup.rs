//! Daily and pre-migration copies (design 10, 4.6). Validate and sync a private
//! `VACUUM INTO` file before linking it under an unused name. The daily check uses
//! its own read-only connection, never the writer's lock. Upkeep logs failures and
//! retries; a migration must wait for its copy to succeed.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, InterruptHandle, OpenFlags};

use crate::db::{self, DbError};
use crate::helpers;
use crate::keep::Directory;
use crate::store::rules::Now;

const DAY: u64 = 86_400;
const DAILY: &str = "queue-";
const MIGRATION: &str = "pre-migration-";
const SIDECARS: [&str; 3] = ["-journal", "-wal", "-shm"];

/// Serialize scratch cleanup and publication in this directory only. Never wait
/// for another copy while opening a database or hold up an unrelated directory.
struct Backups<'a> {
    path: &'a Path,
    dir: Directory,
}

fn same_file(file: &fs::File, path: &Path) -> Result<(), DbError> {
    let at = |e| DbError::Io(path.to_owned(), e);
    let held = file.metadata().map_err(at)?;
    let named = fs::symlink_metadata(path).map_err(at)?;
    if (held.dev(), held.ino()) != (named.dev(), named.ino()) {
        return Err(DbError::CopyRefused(
            "the backup path changed during the copy",
        ));
    }
    Ok(())
}

/// One backup file of the folder, by the stamp in its name.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Copy {
    stamp: u64,
    suffix: u64,
    name: String,
}

fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    let y = y.checked_sub(i64::from(m <= 2))?;
    let era = if y >= 0 { y } else { y.checked_sub(399)? }.checked_div(400)?;
    let yoe = y.checked_sub(era.checked_mul(400)?)?;
    let mp = m.checked_add(if m > 2 { -3 } else { 9 })?;
    let doy = 153i64
        .checked_mul(mp)?
        .checked_add(2)?
        .checked_div(5)?
        .checked_add(d)?
        .checked_sub(1)?;
    let doe = yoe
        .checked_mul(365)?
        .checked_add(yoe.checked_div(4)?)?
        .checked_sub(yoe.checked_div(100)?)?
        .checked_add(doy)?;
    era.checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)
}

fn number_of(digits: &[u8]) -> Option<i64> {
    let mut value = 0i64;
    for &c in digits {
        if !c.is_ascii_digit() {
            return None;
        }
        value = value
            .checked_mul(10)?
            .checked_add(i64::from(c.checked_sub(b'0')?))?;
    }
    Some(value)
}

fn unix_of(y: i64, m: i64, d: i64, h: i64, mi: i64, s: i64) -> Option<u64> {
    let leap = y.rem_euclid(4) == 0 && (y.rem_euclid(100) != 0 || y.rem_euclid(400) == 0);
    let last = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if !(1..=last).contains(&d) || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    let day = i64::try_from(DAY).ok()?;
    let unix = days_from_civil(y, m, d)?
        .checked_mul(day)?
        .checked_add(h.checked_mul(3600)?)?
        .checked_add(mi.checked_mul(60)?)?
        .checked_add(s)?;
    u64::try_from(unix).ok()
}

/// Unix seconds of `YYYY-MM-DDTHH:MM:SSZ`.
pub(crate) fn parse_utc(text: &str) -> Option<u64> {
    let bytes: [u8; 20] = text.as_bytes().try_into().ok()?;
    let [
        y0,
        y1,
        y2,
        y3,
        b'-',
        m0,
        m1,
        b'-',
        d0,
        d1,
        b'T',
        h0,
        h1,
        b':',
        mi0,
        mi1,
        b':',
        s0,
        s1,
        b'Z',
    ] = bytes
    else {
        return None;
    };
    let (y, m, d) = (
        number_of(&[y0, y1, y2, y3])?,
        number_of(&[m0, m1])?,
        number_of(&[d0, d1])?,
    );
    let (h, mi, s) = (
        number_of(&[h0, h1])?,
        number_of(&[mi0, mi1])?,
        number_of(&[s0, s1])?,
    );
    unix_of(y, m, d, h, mi, s)
}

/// Unix seconds of `YYYYMMDD-HHMMSS`.
pub(crate) fn parse_stamp(text: &str) -> Option<u64> {
    let bytes: [u8; 15] = text.as_bytes().try_into().ok()?;
    let [
        y0,
        y1,
        y2,
        y3,
        m0,
        m1,
        d0,
        d1,
        b'-',
        h0,
        h1,
        mi0,
        mi1,
        s0,
        s1,
    ] = bytes
    else {
        return None;
    };
    let (y, m, d) = (
        number_of(&[y0, y1, y2, y3])?,
        number_of(&[m0, m1])?,
        number_of(&[d0, d1])?,
    );
    let (h, mi, s) = (
        number_of(&[h0, h1])?,
        number_of(&[mi0, mi1])?,
        number_of(&[s0, s1])?,
    );
    unix_of(y, m, d, h, mi, s)
}

fn stamp_text(unix: u64) -> String {
    let digits: String = Now(unix)
        .text()
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let (day, time) = digits.split_at_checked(8).unwrap_or((digits.as_str(), ""));
    format!("{day}-{time}")
}

fn parse_copy(name: &str, prefix: &str) -> Option<Copy> {
    let body = name.strip_prefix(prefix)?.strip_suffix(".db")?;
    if body.len() < 15 {
        return None;
    }
    let stamp = parse_stamp(body.get(..15)?)?;
    let suffix = if body.len() == 15 {
        0
    } else {
        let rest = body.get(15..)?.strip_prefix('-')?;
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        rest.parse().ok()?
    };
    Some(Copy {
        stamp,
        suffix,
        name: name.to_owned(),
    })
}

#[derive(Default)]
struct Copies {
    daily: Vec<Copy>,
    migrations: Vec<Copy>,
}

impl<'a> Backups<'a> {
    fn lock(path: &'a Path) -> Result<Self, DbError> {
        let at = |e| DbError::Io(path.to_owned(), e);
        let dir = Directory::open(path).map_err(|e| {
            if e.kind() == io::ErrorKind::NotADirectory {
                DbError::CopyRefused("backups is not a real directory")
            } else {
                at(e)
            }
        })?;
        dir.file().try_lock().map_err(|err| match err {
            fs::TryLockError::WouldBlock => DbError::CopyRefused("another copy is in progress"),
            fs::TryLockError::Error(e) => at(e),
        })?;
        Ok(Self { path, dir })
    }

    fn sync(&self) -> Result<(), DbError> {
        self.dir
            .file()
            .sync_all()
            .map_err(|e| DbError::Io(self.path.to_owned(), e))
    }

    fn discard(&self, names: Vec<String>, allowed: &dyn Fn() -> bool) -> Result<(), DbError> {
        if names.is_empty() {
            return Ok(());
        }
        same_file(self.dir.file(), self.path)?;
        let mut removed = false;
        for name in names {
            let path = self.dir.path().join(&name);
            if !allowed() {
                tracing::warn!(directory = ?self.path, "backup pruning paused");
                break;
            }
            fs::remove_file(path).map_err(|e| DbError::Io(self.path.join(name), e))?;
            removed = true;
        }
        if removed { self.sync() } else { Ok(()) }
    }

    /// Finish the entire scan before removing anything. Only a real regular file
    /// counts; a non-regular scratch name is unsafe for SQLite to reuse.
    fn scan(&self) -> Result<Copies, DbError> {
        same_file(self.dir.file(), self.path)?;
        let at = |e| DbError::Io(self.path.to_owned(), e);
        let mut copies = Copies::default();
        let mut scratch = Vec::new();
        for entry in fs::read_dir(self.dir.path()).map_err(at)? {
            let entry = entry.map_err(at)?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let base = SIDECARS
                .into_iter()
                .find_map(|suffix| name.strip_suffix(suffix))
                .unwrap_or(&name)
                .strip_suffix(".part");
            let candidate = base.unwrap_or(&name);
            let (copy, group) = if let Some(copy) = parse_copy(candidate, DAILY) {
                (copy, &mut copies.daily)
            } else if let Some(copy) = parse_copy(candidate, MIGRATION) {
                (copy, &mut copies.migrations)
            } else {
                continue;
            };
            // DirEntry::metadata, unlike fs::metadata, never follows a link.
            let meta = entry.metadata().map_err(|e| DbError::Io(entry.path(), e))?;
            if base.is_some() {
                if !meta.is_file() {
                    return Err(DbError::CopyRefused("unsafe backup scratch entry"));
                }
                scratch.push(name);
            } else if meta.is_file() {
                group.push(copy);
            }
        }
        self.discard(scratch, &|| true)?;
        Ok(copies)
    }

    /// Future stamps consume slots, but must not evict the newest usable copy.
    /// A new publication can have a smaller suffix than an existing same-second
    /// copy, so reserve it independently. Fill all other slots newest first.
    fn keep(
        &self,
        copies: Copies,
        now: u64,
        published: Option<&str>,
        well: &dyn Fn() -> bool,
    ) -> Result<(), DbError> {
        let mut old = Vec::new();
        for (mut group, limit) in [(copies.daily, 7), (copies.migrations, 3)] {
            if group.len() <= limit {
                continue;
            }
            group.sort_unstable();
            let newest = group.iter().rposition(|copy| copy.stamp <= now);
            let excess = group.len().saturating_sub(limit);
            old.extend(
                group
                    .into_iter()
                    .enumerate()
                    .filter(|(index, copy)| {
                        Some(*index) != newest && Some(copy.name.as_str()) != published
                    })
                    .take(excess)
                    .map(|(_, copy)| copy.name),
            );
        }
        self.discard(old, well)
    }
}

fn free_name(folder: &Path, stem: &str) -> Result<String, DbError> {
    'candidate: for n in 0..1000usize {
        let name = if n == 0 {
            format!("{stem}.db")
        } else {
            format!("{stem}-{n}.db")
        };
        // A dangling link also occupies the name. Never pair a new database
        // with an existing journal or WAL belonging to another file.
        for suffix in std::iter::once("").chain(SIDECARS) {
            let path = folder.join(format!("{name}{suffix}"));
            match fs::symlink_metadata(&path) {
                Ok(_) => continue 'candidate,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(DbError::Io(path, e)),
            }
        }
        return Ok(name);
    }
    Err(DbError::NoBackupName(folder.to_owned()))
}

enum Retention {
    Prune,
    Preserve,
}

/// A hard link publishes without replacement. Sync that name before retiring any
/// older copy. If stopped between link and unlink, only the scratch link goes
/// on the next pass (crash entries 56 and 57).
fn publish(
    conn: &Connection,
    backups: &Backups<'_>,
    prefix: &str,
    now: u64,
    well: &dyn Fn() -> bool,
    retention: Retention,
) -> Result<PathBuf, DbError> {
    if !well() {
        return Err(DbError::CopyRefused(
            "the database is degraded, stopping or awaiting restore reconciliation",
        ));
    }
    same_file(backups.dir.file(), backups.path)?;
    let folder = backups.dir.path();
    let name = free_name(folder, &format!("{prefix}{}", stamp_text(now)))?;
    let final_path = folder.join(&name);
    let part = folder.join(format!("{name}.part"));
    let file = helpers::create_private(&part).map_err(|e| DbError::Io(part.clone(), e))?;
    let copied = (|| -> Result<(), DbError> {
        let part_text = part.to_str().ok_or_else(|| {
            DbError::Io(
                part.clone(),
                io::Error::new(io::ErrorKind::InvalidInput, "backup path is not UTF-8"),
            )
        })?;
        conn.execute("VACUUM INTO ?1", [part_text])?;
        let check_conn = db::connect(&part, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        check_conn.execute_batch("PRAGMA secure_delete = ON;")?;
        let check: String = check_conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(DbError::Corrupt(format!("backup quick_check says {check}")));
        }
        let version: i64 = check_conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > db::SCHEMA_VERSION {
            return Err(DbError::FutureSchema(version, db::SCHEMA_VERSION));
        }
        if version < 0 || (version == 0 && prefix == DAILY) {
            return Err(DbError::CopyRefused("unsupported backup schema"));
        }
        crate::store::check(&check_conn, version)?;
        drop(check_conn);
        file.sync_all().map_err(|e| DbError::Io(part.clone(), e))?;
        if !well() {
            return Err(DbError::CopyRefused(
                "the database is degraded, stopping or awaiting restore reconciliation",
            ));
        }
        same_file(backups.dir.file(), backups.path)?;
        same_file(&file, &part)?;
        fs::hard_link(&part, &final_path).map_err(|e| DbError::Io(final_path.clone(), e))?;
        backups.sync()
    })();
    // On either outcome discard only our scratch names, including SQLite sidecars.
    // Preserve the original error if cleanup itself fails (e.g. a full disk).
    let cleaned = same_file(&file, &part).and_then(|()| backups.scan());
    if let Err(e) = copied {
        if let Err(error) = cleaned {
            tracing::warn!("backup scratch cleanup failed: {error}");
        }
        return Err(e);
    }
    let copies = cleaned?;
    if let Retention::Prune = retention {
        backups.keep(copies, now, Some(&name), well)?;
    }
    Ok(backups.path.join(name))
}

/// The daily check (10): copy when there is no daily file or the newest UTC stamp not in
/// the future is over 24 hours old. The source is a read-only connection of its own, so
/// the writer's lock is never held while the copy runs. `cut` receives that connection's
/// interrupt handle before the copy begins, so that a stop cuts the copy short; its
/// `.part` is thrown away at once. One left by a crash goes at the next start (and at
/// the next check).
pub fn check(
    db_path: &Path,
    backups_dir: &Path,
    well: impl Fn() -> bool,
    cut: impl Fn(InterruptHandle),
) -> Result<Option<PathBuf>, DbError> {
    check_with(db_path, backups_dir, Now::take().0, well, cut)
}

/// The daily check at a given time, for a caller that cannot be stopped.
#[cfg(test)]
fn check_at(
    db_path: &Path,
    backups_dir: &Path,
    now: u64,
    well: impl Fn() -> bool,
) -> Result<Option<PathBuf>, DbError> {
    check_with(db_path, backups_dir, now, well, |_| {})
}

fn check_with(
    db_path: &Path,
    backups_dir: &Path,
    now: u64,
    well: impl Fn() -> bool,
    cut: impl Fn(InterruptHandle),
) -> Result<Option<PathBuf>, DbError> {
    let backups = Backups::lock(backups_dir)?;
    if !well() {
        return Ok(None);
    }
    let copies = backups.scan()?;
    let newest = copies
        .daily
        .iter()
        .filter(|copy| copy.stamp <= now)
        .map(|copy| copy.stamp)
        .max();
    if newest.is_some_and(|stamp| now.saturating_sub(stamp) <= DAY) {
        backups.keep(copies, now, None, &well)?;
        return Ok(None);
    }
    let conn = db::connect(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    cut(conn.get_interrupt_handle());
    conn.busy_timeout(Duration::from_millis(1000))?;
    conn.execute_batch("PRAGMA secure_delete = ON;")?;
    publish(&conn, &backups, DAILY, now, &well, Retention::Prune).map(Some)
}

/// Preserve the exact old schema before any migration, including a pristine v0.
pub(crate) fn pre_migration(conn: &Connection, backups_dir: &Path) -> Result<(), DbError> {
    pre_migration_at(conn, backups_dir, Now::take().0, Retention::Prune)
}

/// Reopening a degraded database may need a migration copy, but cannot retire one.
pub(crate) fn pre_migration_without_pruning(
    conn: &Connection,
    backups_dir: &Path,
) -> Result<(), DbError> {
    pre_migration_at(conn, backups_dir, Now::take().0, Retention::Preserve)
}

fn pre_migration_at(
    conn: &Connection,
    backups_dir: &Path,
    now: u64,
    retention: Retention,
) -> Result<(), DbError> {
    let backups = Backups::lock(backups_dir)?;
    backups.scan()?;
    publish(conn, &backups, MIGRATION, now, &|| true, retention)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_round_trip_the_service_clock() {
        let t = 1_700_000_000u64;
        let stamp = stamp_text(t);
        assert_eq!(parse_stamp(&stamp), Some(t));
        assert_eq!(parse_utc(&Now(t).text()), Some(t));
        for bad in [
            "",
            "20260101-00000",
            "20261301-000000",
            "20260229-000000",
            "20260431-000000",
            "20260101-00000x",
            "20260101T000000",
        ] {
            assert_eq!(parse_stamp(bad), None, "{bad}");
        }
        for bad in [
            "2026-13-01T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01 00:00:00Z",
            "2026-01-01T00:00:00",
        ] {
            assert_eq!(parse_utc(bad), None, "{bad}");
        }
    }

    #[test]
    fn copy_names_carry_a_stamp_and_an_optional_suffix() {
        let copy = parse_copy("queue-20260101-000000.db", "queue-").unwrap();
        assert_eq!(
            (copy.stamp, copy.suffix),
            (parse_stamp("20260101-000000").unwrap(), 0)
        );
        assert_eq!(
            parse_copy("queue-20260101-000000-2.db", "queue-")
                .unwrap()
                .suffix,
            2
        );
        for bad in [
            "queue-20260101-000000.db.part",
            "queue-20260101-000000-x.db",
            "pre-migration-20260101-000000.db",
            "queue-20260101-000000-2",
        ] {
            assert!(parse_copy(bad, "queue-").is_none(), "{bad}");
        }
    }

    #[test]
    fn a_taken_name_is_never_reused() {
        let folder = helpers::test_folder("backup-name");
        crate::sys::write_file(folder.join("queue-20260101-000000.db"), "").unwrap();
        let name = free_name(&folder, "queue-20260101-000000").unwrap();
        assert_eq!(name, "queue-20260101-000000-1.db");
    }

    #[test]
    fn a_copy_is_vacuum_into_rollback_mode_without_sidecars() {
        let folder = helpers::test_folder("backup-vacuum");
        let storage = db::prepare_storage(&folder).unwrap();
        let database = db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
        drop(database);
        let path = check(&storage.db_path, &storage.backups_dir, || true, |_| {})
            .unwrap()
            .unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(
            (bytes[18], bytes[19]),
            (1, 1),
            "the copy must be rollback mode"
        );
        let conn = crate::db::connect(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let check_text: String = conn
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check_text, "ok");
        drop(conn);
        for suffix in ["-wal", "-shm"] {
            let mut beside = path.as_os_str().to_owned();
            beside.push(suffix);
            assert!(fs::symlink_metadata(PathBuf::from(beside)).is_err());
        }
    }

    #[test]
    fn an_unwell_or_corrupt_source_is_never_named() {
        use std::io::{Seek, SeekFrom, Write};
        let folder = helpers::test_folder("backup-corrupt");
        let storage = db::prepare_storage(&folder).unwrap();
        let database = db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
        drop(database);
        assert!(
            check(&storage.db_path, &storage.backups_dir, || false, |_| {})
                .unwrap()
                .is_none()
        );
        assert!(fs::read_dir(&storage.backups_dir).unwrap().next().is_none());
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&storage.db_path)
            .unwrap();
        file.seek(SeekFrom::Start(2 * 4096)).unwrap();
        file.write_all(&vec![0xFF; 4096]).unwrap();
        file.sync_all().unwrap();
        drop(file);
        assert!(check(&storage.db_path, &storage.backups_dir, || true, |_| {}).is_err());
        assert!(fs::read_dir(&storage.backups_dir).unwrap().next().is_none());
    }

    #[test]
    fn future_copies_count_as_newest_and_never_exceed_the_count() {
        let folder = helpers::test_folder("backup-future");
        for i in 1..=6 {
            crate::sys::write_file(folder.join(format!("queue-2030010{i}-000000.db")), "").unwrap();
        }
        let current = [
            "queue-20261220-000000.db",
            "queue-20261219-000000.db",
            "queue-20261218-000000.db",
        ];
        for name in current {
            crate::sys::write_file(folder.join(name), "").unwrap();
        }
        let now = parse_stamp("20261220-000000").unwrap();
        assert_eq!(
            check_at(&folder.join("absent"), &folder, now, || true).unwrap(),
            None
        );
        let left: Vec<String> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left.len(), 7);
        assert!(left.iter().any(|name| name == current[0]));
        assert!(!left.iter().any(|name| name == current[1]));
        assert!(!left.iter().any(|name| name == current[2]));
    }

    fn ready(folder: &Path) -> db::Storage {
        let storage = db::prepare_storage(folder).unwrap();
        let mut database = db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
        assert!(database.ready().is_some());
        storage
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn stopping_before_publication_leaves_the_previous_copy_untouched() {
        let folder = helpers::test_folder("backup-interrupted");
        let storage = ready(&folder);
        let dir = &storage.backups_dir;
        let previous = "queue-20261218-000000.db";
        let old = dir.join(previous);
        fs::copy(&storage.db_path, &old).unwrap();
        let bytes = fs::read(&old).unwrap();
        let now = parse_stamp("20261220-000000").unwrap();
        let result = check_at(&storage.db_path, dir, now, || {
            !dir.join("queue-20261220-000000.db.part").exists()
        });
        assert!(matches!(result, Err(DbError::CopyRefused(_))));
        assert_eq!(names(dir), [previous]);
        assert_eq!(fs::read(old).unwrap(), bytes);
    }

    #[test]
    fn becoming_unwell_after_publication_leaves_all_published_copies() {
        let folder = helpers::test_folder("backup-published");
        let storage = ready(&folder);
        let dir = &storage.backups_dir;
        for day in 1..=7 {
            crate::sys::write_file(dir.join(format!("queue-2026120{day}-000000.db")), "old")
                .unwrap();
        }
        let mut expected = names(dir);
        let latest = "queue-20261220-000000.db";
        expected.push(latest.to_owned());
        let now = parse_stamp("20261220-000000").unwrap();
        let result = check_at(&storage.db_path, dir, now, || !dir.join(latest).exists());
        assert_eq!(result.unwrap(), Some(dir.join(latest)));
        assert_eq!(names(dir), expected);
    }

    #[test]
    fn a_fresh_pass_rechecks_health_before_every_unlink() {
        let folder = helpers::test_folder("backup-prune-health");
        for day in 1..=9 {
            crate::sys::write_file(folder.join(format!("queue-2026120{day}-000000.db")), "old")
                .unwrap();
        }
        let mut expected = names(&folder);
        let oldest = folder.join(expected.remove(0));
        let now = parse_stamp("20261209-000000").unwrap();
        assert_eq!(
            check_at(&folder.join("absent"), &folder, now, || oldest.exists()).unwrap(),
            None
        );
        assert_eq!(names(&folder), expected);
    }

    #[test]
    fn swapping_the_backup_folder_during_pruning_does_not_redirect_an_unlink() {
        let folder = helpers::test_folder("backup-prune-swap");
        let dir = folder.join("backups");
        let saved = folder.join("saved");
        let replacement = folder.join("replacement");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&replacement).unwrap();
        for day in 1..=8 {
            crate::sys::write_file(dir.join(format!("queue-2026120{day}-000000.db")), "old")
                .unwrap();
        }
        let oldest = "queue-20261201-000000.db";
        crate::sys::write_file(replacement.join(oldest), "unrelated").unwrap();
        let first = std::cell::Cell::new(true);
        let now = parse_stamp("20261208-000000").unwrap();
        check_at(&folder.join("absent"), &dir, now, || {
            if !first.replace(false) {
                crate::sys::rename_file(&dir, &saved).unwrap();
                crate::sys::rename_file(&replacement, &dir).unwrap();
            }
            true
        })
        .unwrap();
        assert_eq!(
            fs::read(dir.join(oldest)).ok().as_deref(),
            Some(&b"unrelated"[..])
        );
        assert!(!saved.join(oldest).exists());
    }

    #[test]
    fn kernel_directory_open_rejects_a_fifo_without_a_writer() {
        let folder = helpers::test_folder("backup-fifo");
        let path = folder.join("backups");
        assert!(
            crate::sys::status(std::process::Command::new("mkfifo").arg(&path))
                .unwrap()
                .success()
        );
        assert!(matches!(Backups::lock(&path), Err(DbError::CopyRefused(_))));
    }

    #[test]
    fn eight_future_stamps_cannot_evict_a_fresh_or_newly_due_copy() {
        let folder = helpers::test_folder("backup-rollback");
        let storage = ready(&folder);
        let dir = &storage.backups_dir;
        let daily =
            |stamp| check_at(&storage.db_path, dir, parse_stamp(stamp).unwrap(), || true).unwrap();
        let first = daily("20261219-000000").unwrap();
        assert_eq!(fs::metadata(&first).unwrap().mode() & 0o777, 0o600);
        let future = |i| format!("queue-2030010{i}-000000.db");
        for i in 1..=8 {
            fs::copy(&first, dir.join(future(i))).unwrap();
        }
        let expected = |stamp: &str| {
            std::iter::once(format!("queue-{stamp}.db"))
                .chain((3..=8).map(future))
                .collect::<Vec<_>>()
        };
        assert_eq!(daily("20261220-000000"), None, "exactly 24 hours");
        assert_eq!(
            names(dir),
            expected("20261219-000000"),
            "retention keeps a usable daily copy despite future stamps"
        );
        for i in 1..=2 {
            fs::copy(&first, dir.join(future(i))).unwrap();
        }
        let published = daily("20261220-000001").unwrap();
        assert_eq!(names(dir), expected("20261220-000001"));
        let copy = db::connect(&published, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        crate::store::check(&copy, db::SCHEMA_VERSION).unwrap();
        assert_eq!(daily("20261220-000002"), None);
        assert_eq!(names(dir), expected("20261220-000001"));
    }

    #[test]
    fn links_and_directories_neither_satisfy_age_nor_consume_slots() {
        let folder = helpers::test_folder("backup-decoys");
        let storage = ready(&folder);
        let dir = &storage.backups_dir;
        let link = dir.join("queue-20261219-235959.db");
        std::os::unix::fs::symlink(&storage.db_path, &link).unwrap();
        let occupied = dir.join("queue-20261220-000000.db");
        fs::create_dir(&occupied).unwrap();
        for i in 1..=6 {
            fs::copy(
                &storage.db_path,
                dir.join(format!("queue-2026120{i}-000000.db")),
            )
            .unwrap();
        }
        let now = parse_stamp("20261220-000000").unwrap();
        let path = check_at(&storage.db_path, dir, now, || true).unwrap();
        assert_eq!(path, Some(dir.join("queue-20261220-000000-1.db")));
        assert!(occupied.is_dir());
        assert_eq!(fs::read_link(link).unwrap(), storage.db_path);
        assert!(dir.join("queue-20261201-000000.db").is_file());
    }

    #[test]
    fn a_fresh_pass_discards_only_precise_scratch_and_keeps_three_migrations() {
        let folder = helpers::test_folder("backup-scratch");
        let keep = [
            "other.db.part",
            "pre-migration-20261219-000000.db",
            "pre-migration-20300101-000000-10.db",
            "pre-migration-20300101-000000-9.db",
            "queue-20260230-000000.db.part",
            "queue-20261220-000000.db",
            "queue-20261220-000000.db.part-journal.bak",
            "queue-20261220-000000.db.partial",
            "queue.db.part",
        ];
        let remove = [
            "pre-migration-20300101-000000-2.db",
            "pre-migration-20261218-000000.db",
            "pre-migration-20261218-000000-3.db.part-wal",
            "queue-20261219-000000.db.part-shm",
            "queue-20261219-000000.db.part-journal",
            "queue-20261219-000000.db.part",
        ];
        for name in keep.into_iter().chain(remove) {
            crate::sys::write_file(folder.join(name), "keep or discard").unwrap();
        }
        let now = parse_stamp("20261220-000000").unwrap();
        assert_eq!(
            check_at(&folder.join("absent"), &folder, now, || true).unwrap(),
            None
        );
        assert_eq!(names(&folder), keep);
    }

    #[test]
    fn unsafe_scratch_aborts_before_cleanup_or_publication() {
        let folder = helpers::test_folder("backup-unsafe");
        let storage = ready(&folder);
        let dir = &storage.backups_dir;
        let scratch = dir.join("queue-20261219-000000.db.part");
        crate::sys::write_file(&scratch, "unfinished").unwrap();
        let link = dir.join("queue-20261220-000000.db.part-journal");
        std::os::unix::fs::symlink(&storage.db_path, &link).unwrap();
        let before = names(dir);
        let now = parse_stamp("20261220-000000").unwrap();
        assert!(matches!(
            check_at(&storage.db_path, dir, now, || true),
            Err(DbError::CopyRefused(_))
        ));
        assert_eq!(names(dir), before);
        assert_eq!(fs::read_link(link).unwrap(), storage.db_path);
    }

    #[test]
    fn a_name_taken_during_copy_is_not_replaced() {
        let folder = helpers::test_folder("backup-no-clobber");
        let storage = ready(&folder);
        let dir = &storage.backups_dir;
        let name = "queue-20261220-000000.db";
        let now = parse_stamp("20261220-000000").unwrap();
        let result = check_at(&storage.db_path, dir, now, || {
            if dir.join(format!("{name}.part")).exists() {
                crate::sys::write_file(dir.join(name), "winner").unwrap();
            }
            true
        });
        assert!(
            matches!(result, Err(DbError::Io(_, e)) if e.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(names(dir), [name]);
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"winner");
    }

    #[test]
    fn pre_migration_copies_pristine_zero_but_rejects_a_broken_schema() {
        let folder = helpers::test_folder("backup-zero");
        let storage = db::prepare_storage(&folder).unwrap();
        let conn = db::connect_default(&storage.db_path).unwrap();
        conn.execute_batch("PRAGMA user_version = 0;").unwrap();
        let dir = &storage.backups_dir;
        pre_migration(&conn, dir).unwrap();
        let before = names(dir);
        let [name] = before.as_slice() else {
            panic!("expected one pre-migration copy: {before:?}");
        };
        assert!(name.starts_with(MIGRATION));
        let path = dir.join(name);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let copy = db::connect(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let number = |sql| copy.query_row::<i64, _, _>(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(number("PRAGMA user_version"), 0);
        assert_eq!(
            number("SELECT count(*) FROM sqlite_schema WHERE type='table'"),
            0
        );
        // quick_check still passes: only the version-aware store check detects missing meta.
        conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        assert!(matches!(pre_migration(&conn, dir), Err(DbError::Store(_))));
        assert_eq!(names(dir), before);
    }

    #[test]
    fn valid_v1_publication_and_newest_nonfuture_survive_a_suffix_gap() {
        let folder = helpers::test_folder("backup-v1");
        let storage = db::prepare_storage(&folder).unwrap();
        let conn = db::connect_default(&storage.db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('order_no', '7');
             PRAGMA user_version = 1;",
        )
        .unwrap();
        let dir = &storage.backups_dir;
        let existing = "pre-migration-20261220-000000-10.db";
        let future = "pre-migration-20300101-000000.db";
        for name in [existing, future, "pre-migration-20290101-000000.db"] {
            fs::copy(&storage.db_path, dir.join(name)).unwrap();
        }
        let now = parse_stamp("20261220-000000").unwrap();
        pre_migration_at(&conn, dir, now, Retention::Prune).unwrap();
        let current = "pre-migration-20261220-000000.db";
        assert_eq!(names(dir), [existing, current, future]);
        let path = dir.join(current);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let copy = db::connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let version: i64 = copy
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        let value: String = copy
            .query_row("SELECT value FROM meta WHERE key='order_no'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(value, "7");
    }

    #[test]
    fn migration_cannot_discard_an_in_progress_daily_copy() {
        let home = helpers::test_folder("backup-copy-guard");
        let storage = ready(&home);
        let dir = &storage.backups_dir;
        let conn = db::connect_default(&storage.db_path).unwrap();
        let now = parse_stamp("20261220-000000").unwrap();
        let scratch = dir.join("queue-20261220-000000.db.part");
        let attempted = std::cell::Cell::new(false);
        let refused = std::cell::Cell::new(false);
        let daily = check_at(&storage.db_path, dir, now, || {
            if scratch.exists()
                && !attempted.replace(true)
                && let Err(DbError::CopyRefused("another copy is in progress")) =
                    pre_migration_at(&conn, dir, now, Retention::Prune)
            {
                refused.set(true);
            }
            true
        });
        assert_eq!(
            (
                attempted.get(),
                refused.get(),
                daily.is_ok_and(|p| p.is_some())
            ),
            (true, true, true),
            "a migration cannot race daily scratch cleanup"
        );
        pre_migration_at(&conn, dir, now, Retention::Prune).unwrap();
        assert_eq!(
            names(dir),
            [
                "pre-migration-20261220-000000.db",
                "queue-20261220-000000.db"
            ]
        );
        for name in names(dir) {
            let copy = db::connect(dir.join(name), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            crate::store::check(&copy, db::SCHEMA_VERSION).unwrap();
        }
    }

    #[test]
    fn a_recovery_migration_copy_does_not_prune_published_backups() {
        let folder = helpers::test_folder("backup-reopen");
        let conn = db::connect_default(folder.join("source")).unwrap();
        conn.execute_batch("PRAGMA user_version = 0;").unwrap();
        let dir = folder.join("backups");
        fs::create_dir(&dir).unwrap();
        for name in [
            "pre-migration-19700101-000000.db",
            "pre-migration-19700101-000000-1.db",
            "pre-migration-19700101-000000-2.db",
        ] {
            crate::sys::write_file(dir.join(name), "previous copy").unwrap();
        }
        pre_migration_at(&conn, &dir, 0, Retention::Preserve).unwrap();
        assert_eq!(
            names(&dir),
            [
                "pre-migration-19700101-000000-1.db",
                "pre-migration-19700101-000000-2.db",
                "pre-migration-19700101-000000-3.db",
                "pre-migration-19700101-000000.db",
            ]
        );
    }

    #[test]
    fn a_non_ascii_name_is_not_a_copy() {
        assert!(parse_copy("queue-20260101-1가나다.db", "queue-").is_none());
    }
}
