use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use velody_queue::db::{Database, DegradedReason, open_database};
use velody_queue::degraded;

mod support;
#[path = "support/watch.rs"]
mod watch;
use support::TestDir;
use watch::WatchStop;

fn fresh_dir(tag: &str) -> TestDir {
    let dir = TestDir::new(&format!("velody-queue-test-{tag}"));
    std::fs::create_dir(dir.join("backups")).expect("backups dir");
    dir
}

fn make_healthy(dir: &Path) -> PathBuf {
    let db_path = dir.join("queue.db");
    match open_database(&db_path, &dir.join("backups")) {
        Ok(Database::Ready(_)) => db_path,
        Ok(Database::Degraded { reason, cause }) => panic!("degraded: {reason:?} {cause}"),
        Err(err) => panic!("error: {err}"),
    }
}

#[test]
fn startup_obeys_the_busy_timeout() {
    let dir = fresh_dir("busy");
    let db_path = make_healthy(&dir);
    let holder = velody_queue::db::open(&db_path).unwrap();
    holder
        .execute_batch("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE")
        .unwrap();
    let started = std::time::Instant::now();
    let err = open_database(&db_path, &dir.join("backups"))
        .err()
        .expect("opening must report the lock");
    assert_eq!(err.exit_code(), 2);
    assert!((Duration::from_millis(950)..Duration::from_secs(2)).contains(&started.elapsed()));
}

#[test]
fn recovery_reopens_only_a_nonempty_database() {
    for (tag, state) in [
        ("present", None),
        ("absent", Some(false)),
        ("empty", Some(true)),
    ] {
        let dir = fresh_dir(tag);
        let path = dir.join("queue.db");
        match state {
            None => {
                make_healthy(&dir);
            }
            Some(true) => {
                std::fs::File::create(&path).unwrap();
            }
            Some(false) => {}
        }
        let db = Arc::new(Mutex::new(Database::Degraded {
            reason: DegradedReason::DiskFull,
            cause: "fixture".into(),
        }));
        let _watch = WatchStop::start(Arc::default(), |stopping, back| {
            degraded::watch(
                Arc::clone(&db),
                path.clone(),
                dir.join("backups"),
                dir.join("run"),
                Duration::from_millis(10),
                stopping,
                back,
            )
            .unwrap()
        });
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(2))
            .unwrap();
        let corrupt = loop {
            match &*db.lock().unwrap() {
                Database::Ready(_) => break false,
                Database::Degraded {
                    reason: DegradedReason::DatabaseCorrupt,
                    ..
                } => break true,
                Database::Degraded { .. } => {}
            }
            assert!(
                std::time::Instant::now() < deadline,
                "recovery did not examine the database"
            );
            velody_queue::sys::sleep(Duration::from_millis(10));
        };
        assert_eq!(corrupt, state.is_some(), "{tag}");
        if let Some(empty) = state {
            assert_eq!(path.metadata().ok().map(|m| m.len()), empty.then_some(0));
        }
    }
}

#[test]
fn a_database_read_error_does_not_restart_as_disk_full() {
    use rusqlite::ffi;
    use velody_queue::store::Error;
    let failure = |code| Error::from(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
    assert!(matches!(failure(ffi::SQLITE_IOERR_READ), Error::Corrupt(_)));
    assert!(matches!(failure(ffi::SQLITE_IOERR_WRITE), Error::DiskFull));
}

/// A rollback journal left by a sudden end in the middle of a write is played back by the
/// opening itself: the next start is healthy and the half-written pages are gone.
#[test]
fn hot_rollback_journal_is_rolled_back_and_the_start_is_healthy() {
    let dir = fresh_dir("hot-journal");
    let live = dir.join("live.db");
    let conn = velody_queue::db::open(&live).expect("source connection");
    conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA cache_size = 2;")
        .expect("rollback journal, small page cache");
    conn.execute_batch(
        "CREATE TABLE old (id INT PRIMARY KEY, data BLOB);
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 19)
         INSERT INTO old SELECT i, randomblob(4096) FROM n;",
    )
    .expect("twenty rows of one page");
    let fingerprint = "SELECT group_concat(id || ':' || hex(substr(data, 1, 16)), ',') FROM (SELECT * FROM old ORDER BY id)";
    let before: String = conn
        .query_row(fingerprint, [], |row| row.get(0))
        .expect("rows before the write");
    conn.execute_batch("BEGIN EXCLUSIVE; UPDATE old SET data = randomblob(4096) WHERE id < 15;")
        .expect("a write in progress");
    // What a `kill -9` leaves behind: the database half written, the journal with the old pages.
    let db_path = dir.join("queue.db");
    std::fs::copy(&live, &db_path).expect("copy the half-written database");
    std::fs::copy(dir.join("live.db-journal"), dir.join("queue.db-journal"))
        .expect("copy the hot journal");
    conn.execute_batch("ROLLBACK")
        .expect("end the write on the source");
    drop(conn);
    let Database::Ready(ready) =
        open_database(&db_path, &dir.join("backups")).expect("the hot journal bricked the start")
    else {
        panic!("a hot journal made the database degraded");
    };
    let check: String = ready
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .expect("quick_check");
    assert_eq!(check, "ok");
    let after: String = ready
        .query_row(fingerprint, [], |row| row.get(0))
        .expect("rows after the rollback");
    assert_eq!(before, after, "the half-written pages were not rolled back");
    assert!(
        !dir.join("queue.db-journal").exists(),
        "the hot journal stayed"
    );
    drop(ready);
    assert!(
        matches!(
            open_database(&db_path, &dir.join("backups")),
            Ok(Database::Ready(_))
        ),
        "the start after the rollback"
    );
}
