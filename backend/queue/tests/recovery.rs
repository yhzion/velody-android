use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use velody_queue::db::{Database, DegradedReason, open_database};
use velody_queue::degraded;

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn fresh_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "velody-queue-test-{}-{tag}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("backups")).expect("test dirs");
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

fn hold_lock(db_path: PathBuf, hold: Duration) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let conn = velody_queue::db::open(&db_path).expect("holder connection");
        conn.execute_batch("PRAGMA journal_mode = DELETE")
            .expect("rollback journal for a blocking lock");
        conn.execute("BEGIN EXCLUSIVE", []).expect("exclusive lock");
        std::thread::sleep(hold);
        conn.execute("COMMIT", []).expect("commit");
    })
}

#[test]
fn busy_database_waits_and_recovers_within_timeout() {
    let dir = fresh_dir("busy-short");
    let db_path = make_healthy(&dir);
    let holder = hold_lock(db_path.clone(), Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(200));
    let started = std::time::Instant::now();
    let outcome = open_database(&db_path, &dir.join("backups"));
    holder.join().expect("holder thread");
    assert!(
        started.elapsed() >= Duration::from_millis(1500),
        "opening did not wait for the foreign lock"
    );
    assert!(
        matches!(outcome, Ok(Database::Ready(_))),
        "expected Ready after the lock clears"
    );
}

#[test]
fn busy_database_longer_than_timeout_is_fatal_not_degraded() {
    let dir = fresh_dir("busy-long");
    let db_path = make_healthy(&dir);
    let holder = hold_lock(db_path.clone(), Duration::from_millis(6500));
    std::thread::sleep(Duration::from_millis(200));
    let err = match open_database(&db_path, &dir.join("backups")) {
        Ok(_) => panic!("busy past timeout must neither open nor degrade"),
        Err(err) => err,
    };
    assert_eq!(err.exit_code(), 2, "busy past timeout exits 2, got {err}");
    holder.join().expect("holder thread");
}

#[test]
fn disk_full_recovers_when_space_returns_with_short_interval() {
    let dir = fresh_dir("recover");
    let db_path = make_healthy(&dir);
    let database = Arc::new(Mutex::new(Database::Degraded {
        reason: DegradedReason::DiskFull,
        cause: "made up for the test".into(),
    }));
    degraded::watch(
        Arc::clone(&database),
        db_path.clone(),
        dir.join("backups"),
        dir.join("runtime"),
        Duration::from_millis(50),
        Arc::default(),
        || Ok(()),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let ready = matches!(*database.lock().expect("database lock"), Database::Ready(_));
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "recovery did not turn Ready"
        );
        std::thread::sleep(Duration::from_millis(20));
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
