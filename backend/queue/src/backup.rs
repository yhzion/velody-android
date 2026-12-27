//! The daily copy and the copy before a migration (design 10, 4.6): a read-only
//! connection of its own, `VACUUM INTO` a private `.part`, sync its data, publish the
//! name by rename, sync the folder, then keep seven daily and three pre-migration copies
//! by filename stamp. A failed copy is logged and retried at the next check; it never
//! degrades the service and holds none of the writer's locks.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::db::{self, DbError};
use crate::helpers;
use crate::store::rules::Now;

const DAY: u64 = 86_400;
/// One copy at a time: scratch, name choice, publication and retention see one folder.
static COPY_LOCK: Mutex<()> = Mutex::new(());

fn lock_copy() -> MutexGuard<'static, ()> {
    COPY_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The backups folder must be a real directory, never a link swapped in later.
fn real_dir(folder: &Path) -> Result<(), DbError> {
    if fs::symlink_metadata(folder).is_ok_and(|m| m.file_type().is_dir()) {
        return Ok(());
    }
    Err(DbError::Io(
        folder.to_owned(),
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "backups is not a real directory",
        ),
    ))
}

/// One backup file of the folder, by the stamp in its name.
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
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 59 {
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

fn list(folder: &Path, prefix: &str) -> io::Result<Vec<Copy>> {
    let entries = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut copies = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Ok(name) = entry.file_name().into_string()
            && let Some(copy) = parse_copy(&name, prefix)
        {
            copies.push(copy);
        }
    }
    Ok(copies)
}

/// A `.part` and any sidecars SQLite left beside it are scratch, never a backup.
fn discard_parts(folder: &Path) {
    if !fs::symlink_metadata(folder).is_ok_and(|m| m.file_type().is_dir()) {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".db.part") {
            let path = entry.path();
            if let Err(e) = fs::remove_file(&path)
                && e.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!("stale backup part {name} stays: {e}");
            }
        }
    }
}

/// Keep the newest seven daily and three pre-migration copies, counted apart; a copy
/// older than the count goes by its filename stamp, never by mtime. A stamp in the
/// future is kept apart and never pushes out a current copy.
fn keep(folder: &Path, now: u64) {
    if !fs::symlink_metadata(folder).is_ok_and(|m| m.file_type().is_dir()) {
        tracing::warn!("the backups folder is not a real directory; retention is skipped");
        return;
    }
    for (prefix, count) in [("queue-", 7), ("pre-migration-", 3)] {
        let copies = match list(folder, prefix) {
            Ok(copies) => copies,
            Err(e) => {
                tracing::warn!("the backups folder cannot be listed: {e}");
                continue;
            }
        };
        let (mut current, mut future): (Vec<Copy>, Vec<Copy>) =
            copies.into_iter().partition(|c| c.stamp <= now);
        current.sort_by_key(|c| (c.stamp, c.suffix));
        future.sort_by_key(|c| (c.stamp, c.suffix));
        let old = current.len().saturating_sub(count);
        let old_future = future.len().saturating_sub(count);
        for copy in current
            .into_iter()
            .take(old)
            .chain(future.into_iter().take(old_future))
        {
            let path = folder.join(&copy.name);
            if let Err(e) = fs::remove_file(&path)
                && e.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!("the old backup {} stays: {e}", copy.name);
            }
        }
    }
    discard_parts(folder);
}

fn free_name(folder: &Path, stem: &str) -> Result<String, DbError> {
    let mut taken = std::collections::HashSet::new();
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            if let Ok(name) = entry.file_name().into_string() {
                taken.insert(name);
            }
        }
    }
    for n in 0..1000usize {
        let name = if n == 0 {
            format!("{stem}.db")
        } else {
            format!("{stem}-{n}.db")
        };
        if !taken.contains(&name) {
            return Ok(name);
        }
    }
    Err(DbError::NoBackupName(folder.to_owned()))
}

/// `VACUUM INTO` a private empty `.part`, check it, fsync its data, rename to an unused
/// name and fsync the folder (crash entries 56 and 57). A copy is named only when the
/// database was well before and after; a failed copy leaves no final name and no scratch.
fn publish(
    conn: &Connection,
    folder: &Path,
    stem: &str,
    well: &dyn Fn() -> bool,
) -> Result<PathBuf, DbError> {
    if !well() {
        return Err(DbError::CopyRefused("the database is degraded or stopping"));
    }
    real_dir(folder)?;
    let name = free_name(folder, stem)?;
    let final_path = folder.join(&name);
    let part = folder.join(format!("{name}.part"));
    let copied = (|| -> Result<(), DbError> {
        drop(helpers::create_private(&part).map_err(|e| DbError::Io(part.clone(), e))?);
        let part_text = part.to_str().ok_or_else(|| {
            DbError::Io(
                part.clone(),
                io::Error::new(io::ErrorKind::InvalidInput, "backup path is not UTF-8"),
            )
        })?;
        conn.execute("VACUUM INTO ?1", [part_text])?;
        let check_conn = crate::db::connect(&part, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let check: String = check_conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        drop(check_conn);
        if check != "ok" {
            return Err(DbError::Corrupt(format!("backup quick_check says {check}")));
        }
        db::open_private(&part, false)?
            .sync_all()
            .map_err(|e| DbError::Io(part.clone(), e))?;
        if !well() {
            return Err(DbError::CopyRefused("the database is degraded or stopping"));
        }
        real_dir(folder)?;
        crate::sys::rename_file(&part, &final_path).map_err(|e| DbError::Io(part.clone(), e))?;
        helpers::sync_dir(folder).map_err(|e| DbError::Io(folder.to_owned(), e))?;
        Ok(())
    })();
    if let Err(e) = copied {
        if let Err(error) = fs::remove_file(&part)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("stale backup part {} stays: {error}", part.display());
        }
        for suffix in ["-journal", "-wal", "-shm"] {
            let mut sidecar = part.as_os_str().to_owned();
            sidecar.push(suffix);
            if let Err(error) = fs::remove_file(PathBuf::from(sidecar))
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!("stale backup sidecar of {} stays: {error}", part.display());
            }
        }
        return Err(e);
    }
    Ok(final_path)
}

/// The daily check (10): copy when there is no daily file or the newest UTC stamp not in
/// the future is over 24 hours old. The source is a read-only connection of its own, so
/// the writer's lock is never held while the copy runs. A `.part` left by a stop is
/// thrown away at the next start (and at the next check).
pub fn check(
    db_path: &Path,
    backups_dir: &Path,
    well: impl Fn() -> bool,
) -> Result<Option<PathBuf>, DbError> {
    let _guard = lock_copy();
    real_dir(backups_dir)?;
    if !well() {
        return Ok(None);
    }
    let now = Now::take().0;
    discard_parts(backups_dir);
    let daily = list(backups_dir, "queue-").map_err(|e| DbError::Io(backups_dir.to_owned(), e))?;
    let newest = daily
        .iter()
        .filter(|copy| copy.stamp <= now)
        .map(|copy| copy.stamp)
        .max();
    if newest.is_some_and(|stamp| now.saturating_sub(stamp) <= DAY) {
        return Ok(None);
    }
    let conn = crate::db::connect(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::from_millis(1000))?;
    conn.execute_batch("PRAGMA secure_delete = ON;")?;
    let stem = format!("queue-{}", stamp_text(now));
    let path = publish(&conn, backups_dir, &stem, &well)?;
    drop(conn);
    keep(backups_dir, now);
    Ok(Some(path))
}

/// The backup before a migration (10): its own name, the same publication and retention.
pub(crate) fn pre_migration(conn: &Connection, backups_dir: &Path) -> Result<(), DbError> {
    let _guard = lock_copy();
    real_dir(backups_dir)?;
    let now = Now::take().0;
    discard_parts(backups_dir);
    let stem = format!("pre-migration-{}", stamp_text(now));
    publish(conn, backups_dir, &stem, &|| true)?;
    keep(backups_dir, now);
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
        let path = check(&storage.db_path, &storage.backups_dir, || true)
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
            check(&storage.db_path, &storage.backups_dir, || false)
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
        assert!(check(&storage.db_path, &storage.backups_dir, || true).is_err());
        assert!(fs::read_dir(&storage.backups_dir).unwrap().next().is_none());
    }

    #[test]
    fn future_copies_never_evict_the_newest_current_copy() {
        let folder = helpers::test_folder("backup-future");
        let now = 1_700_000_000u64;
        for i in 1..=7 {
            crate::sys::write_file(folder.join(format!("queue-2030010{i}-000000.db")), "").unwrap();
        }
        let current = format!("queue-{}.db", stamp_text(now));
        crate::sys::write_file(folder.join(&current), "").unwrap();
        keep(&folder, now);
        assert!(folder.join(&current).exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 8);
    }

    #[test]
    fn a_non_ascii_name_is_not_a_copy() {
        assert!(parse_copy("queue-20260101-1가나다.db", "queue-").is_none());
    }
}
