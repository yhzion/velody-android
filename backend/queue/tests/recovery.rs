use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use velody_queue::db::{self, Database, DegradedReason, open_database};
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

const SCHEMA_ONE: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                          PRAGMA user_version = 1;";

fn old_database(dir: &Path, statements: &[&str]) -> PathBuf {
    let path = dir.join("queue.db");
    let conn = db::connect_default(&path).unwrap();
    for sql in statements {
        conn.execute_batch(sql).unwrap();
    }
    path
}

fn wal_writer(path: &Path) -> Connection {
    let writer = db::open(path).unwrap();
    writer
        .set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
    writer
}

fn version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

fn only_backup(dir: &Path) -> Connection {
    let mut files = dir.join("backups").read_dir().unwrap();
    let file = files.next().expect("pre-migration backup").unwrap();
    assert!(files.next().is_none(), "another backup or leftover part");
    let name = file.file_name().into_string().unwrap();
    assert!(name.starts_with("pre-migration-") && name.ends_with(".db"));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    db::connect(file.path(), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

#[test]
fn an_existing_empty_sqlite_schema_zero_is_backed_up_once() {
    let dir = fresh_dir("pristine");
    let path = old_database(&dir, &["PRAGMA user_version = 0;"]);
    assert!(path.metadata().unwrap().len() > 0);
    make_healthy(&dir);
    make_healthy(&dir);
    let original = only_backup(&dir);
    assert_eq!(version(&original), 0);
    let mut objects = original.prepare("SELECT 1 FROM sqlite_schema").unwrap();
    assert!(!objects.exists([]).unwrap());
    let live = db::connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(version(&live), 2);
    assert_eq!(velody_queue::store::counters(&live).unwrap().order_no, 0);
}

#[test]
fn schema_one_keeps_metadata_and_seeds_only_missing_counters() {
    let dir = fresh_dir("schema-one");
    let path = dir.join("queue.db");
    // Keep the schema and values in the WAL, ahead of the main file header.
    let writer = wal_writer(&path);
    writer.execute_batch(SCHEMA_ONE).unwrap();
    writer
        .execute_batch("INSERT INTO meta VALUES ('example', 'kept'), ('order_no', '7');")
        .unwrap();
    drop(writer);
    assert_eq!(&std::fs::read(&path).unwrap()[60..64], &0_i32.to_be_bytes());
    make_healthy(&dir);
    make_healthy(&dir);
    let original = only_backup(&dir);
    assert_eq!(version(&original), 1);
    let tables: String = original
        .query_row(
            "SELECT group_concat(name) FROM sqlite_schema WHERE type = 'table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, "meta");
    let metadata = |conn: &Connection| {
        conn.query_row(
            "SELECT group_concat(key || '=' || value ORDER BY key) FROM meta WHERE key != 'boot_id'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    assert_eq!(metadata(&original), "example=kept,order_no=7");
    assert!(
        !original
            .prepare("SELECT 1 FROM meta WHERE key = 'boot_id'")
            .unwrap()
            .exists([])
            .unwrap()
    );
    let live = db::connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(version(&live), 2);
    assert_eq!(metadata(&live), "example=kept,gap_seq=0,order_no=7");
}

#[test]
fn failed_publication_leaves_schema_one_byte_identical() {
    let dir = fresh_dir("blocked-copy");
    let path = old_database(&dir, &[SCHEMA_ONE]);
    let before = std::fs::read(&path).unwrap();
    let blocked = dir.join("not-a-directory");
    std::fs::File::create(&blocked).unwrap();
    assert!(matches!(
        open_database(&path, &blocked),
        Err(db::DbError::CopyRefused(_))
    ));
    assert!(std::fs::read(&path).unwrap() == before);
    assert!(!dir.join("queue.db-wal").exists());
    make_healthy(&dir);
    assert_eq!(version(&only_backup(&dir)), 1);
}

#[test]
fn foreign_schema_zero_and_malformed_schema_one_are_not_copied_or_changed() {
    for (schema, fault) in [
        ("PRAGMA user_version = 0;", "CREATE TABLE old (id INTEGER);"),
        (
            "PRAGMA user_version = 1;",
            "CREATE TABLE meta (key, value);",
        ),
        (
            "PRAGMA user_version = 1;",
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL CHECK(value <> '0'));",
        ),
        (
            "PRAGMA user_version = 1;",
            "CREATE TABLE meta (value TEXT NOT NULL, key TEXT PRIMARY KEY);",
        ),
        (SCHEMA_ONE, "CREATE TABLE other (data TEXT);"),
        (SCHEMA_ONE, "INSERT INTO meta VALUES ('order_no', 'wrong');"),
        (SCHEMA_ONE, "INSERT INTO meta VALUES ('gap_seq', '-1');"),
        (
            SCHEMA_ONE,
            "INSERT INTO meta VALUES ('order_no', '9223372036854775807');",
        ),
    ] {
        let dir = fresh_dir("unsupported");
        let path = old_database(&dir, &[schema, fault]);
        let before = std::fs::read(&path).unwrap();
        let backups = dir.join("backups");
        assert!(
            matches!(
                open_database(&path, &backups),
                Ok(Database::Degraded {
                    reason: DegradedReason::DatabaseCorrupt,
                    ..
                })
            ),
            "{fault}"
        );
        assert!(std::fs::read(&path).unwrap() == before, "{fault}");
        assert!(backups.read_dir().unwrap().next().is_none(), "{fault}");
    }
}

#[test]
fn a_future_version_in_the_wal_is_refused_without_checkpointing() {
    let dir = fresh_dir("future-wal");
    let path = make_healthy(&dir);
    let writer = wal_writer(&path);
    writer.execute_batch("PRAGMA user_version = 3;").unwrap();
    drop(writer);
    let wal = dir.join("queue.db-wal");
    let committed = std::fs::read(&wal).unwrap();
    let before = std::fs::read(&path).unwrap();
    assert_eq!(&before[60..64], &2_i32.to_be_bytes());
    let backups = dir.join("backups");
    let error = open_database(&path, &backups).err().expect("newer WAL");
    assert_eq!(error.exit_code(), 3);
    assert!(std::fs::read(&path).unwrap() == before);
    assert!(std::fs::read(wal).unwrap() == committed);
    assert!(backups.read_dir().unwrap().next().is_none());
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
fn restore_refuses_half_own_settings_like_the_service() {
    use std::process::Command;
    let dir = TestDir::new("velody-queue-restore-half");
    let home = dir.join("home");
    let queue = home.join(".local/share/velody/queue");
    std::fs::create_dir_all(queue.join("backups")).unwrap();
    velody_queue::sys::write_file(
        queue.join("backups/queue-20261220-090000.db"),
        b"not a database\n",
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_velody-queue"));
    cmd.args(["restore", "backups/queue-20261220-090000.db"])
        .env_clear()
        .env("HOME", &home)
        .env("VELODY_QUEUE_UNIT_PREFIX", "vqt-other")
        .env("PATH", "/usr/bin:/bin");
    let status = velody_queue::sys::status(&mut cmd).unwrap();
    assert_eq!(status.code(), Some(2));
    assert!(!queue.join("queue.lock").exists());
}

#[test]
fn a_database_read_error_does_not_restart_as_disk_full() {
    use rusqlite::ffi;
    use velody_queue::store::Error;
    let failure = |code| Error::from(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
    assert!(matches!(failure(ffi::SQLITE_IOERR_READ), Error::Corrupt(_)));
    assert!(matches!(failure(ffi::SQLITE_IOERR_WRITE), Error::DiskFull));
}

#[test]
fn a_first_start_retries_with_its_empty_database_and_initial_journal() {
    let dir = fresh_dir("initial-journal");
    let source = dir.join("first.db");
    let conn = db::connect_default(&source).unwrap();
    conn.execute_batch("PRAGMA journal_mode = DELETE; BEGIN; CREATE TABLE first (n INT);")
        .unwrap();
    let journal = std::fs::read(dir.join("first.db-journal")).unwrap();
    assert!(journal.len() >= 20 && journal[16..20] == [0; 4]);
    let path = dir.join("queue.db");
    let sidecar = dir.join("queue.db-journal");
    std::fs::copy(&source, &path).unwrap();
    assert_eq!(path.metadata().unwrap().len(), 0);
    conn.execute_batch("ROLLBACK").unwrap();
    drop(conn);

    let backups = dir.join("backups");
    let wal = dir.join("queue.db-wal");
    let refused = || {
        assert!(matches!(
            open_database(&path, &backups).unwrap(),
            Database::Degraded {
                reason: DegradedReason::DatabaseCorrupt,
                ..
            }
        ));
    };
    let mut later = journal.clone();
    later[16..20].copy_from_slice(&1u32.to_be_bytes());
    velody_queue::sys::write_file(&sidecar, &later).unwrap();
    refused();
    assert_eq!(std::fs::read(&sidecar).unwrap(), later);
    velody_queue::sys::write_file(&sidecar, &journal).unwrap();
    velody_queue::sys::write_file(&wal, b"committed WAL bytes").unwrap();
    refused();
    assert_eq!(std::fs::read(&wal).unwrap(), b"committed WAL bytes");
    assert_eq!(std::fs::read(&sidecar).unwrap(), journal);
    std::fs::remove_file(wal).unwrap();
    std::fs::remove_file(&path).unwrap();
    refused();
    assert!(!path.exists());
    assert_eq!(std::fs::read(&sidecar).unwrap(), journal);

    velody_queue::sys::write_file(&path, b"").unwrap();
    let Database::Ready(ready) = open_database(&path, &backups).unwrap() else {
        panic!("an interrupted first transaction must not brick startup");
    };
    assert_eq!(version(&ready), db::SCHEMA_VERSION);
    assert!(!sidecar.exists());
    assert!(backups.read_dir().unwrap().next().is_none());
}

/// A rollback journal left by a sudden end in the middle of a write is played back by the
/// opening itself: the next start is healthy and the half-written pages are gone.
#[test]
fn hot_rollback_journal_is_rolled_back_and_the_start_is_healthy() {
    let dir = fresh_dir("hot-journal");
    let live = dir.join("live.db");
    let Database::Ready(conn) =
        open_database(&live, &dir.join("backups")).expect("source connection")
    else {
        panic!("the source database is degraded");
    };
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

/// A queue home of its own whose healthy file is also its only backup.
fn restore_home(tag: &str) -> (TestDir, PathBuf) {
    let dir = fresh_dir(tag);
    make_healthy(&dir);
    let backup = dir.join("backups/copy.db");
    std::fs::copy(dir.join("queue.db"), &backup).expect("backup copy");
    (dir, backup)
}

/// `velody-queue restore` answers from the backup alone: a refusal there comes
/// before any unit is listed, so no manager is needed.
fn restore_exit(dir: &Path) -> std::process::Output {
    use std::process::Command;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_velody-queue"));
    cmd.args(["restore", "backups/copy.db"])
        .env_clear()
        .env("HOME", dir)
        .env("VELODY_QUEUE_HOME", dir)
        .env("VELODY_QUEUE_UNIT_PREFIX", "vqt-other")
        .env("PATH", "/usr/bin:/bin");
    velody_queue::sys::output(&mut cmd).expect("run restore")
}

fn restore_stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn restore_names_a_newer_backup_before_reading_its_schema() {
    let (dir, backup) = restore_home("restore-future");
    let conn = db::connect_default(&backup).expect("open the copy");
    conn.execute_batch(
        "PRAGMA writable_schema = ON; UPDATE sqlite_schema SET sql = 'CREATE TABLE' WHERE name = 'meta'; PRAGMA user_version = 3;",
    )
    .expect("a newer schema this SQLite cannot parse");
    drop(conn);
    assert!(
        db::connect_default(&backup)
            .expect("reopen the copy")
            .prepare("SELECT 1 FROM meta")
            .is_err(),
        "fixture: the schema cannot be parsed"
    );
    let before = std::fs::read(&backup).unwrap();
    let out = restore_exit(&dir);
    assert_eq!(out.status.code(), Some(3), "{}", restore_stderr(&out));
    assert!(restore_stderr(&out).contains("schema 3 is newer"));
    assert!(std::fs::read(&backup).unwrap() == before);
    assert!(!dir.join("restore-in-progress").exists());
}

#[test]
fn restore_refuses_a_backup_with_a_sidecar_that_holds_commits() {
    let (dir, backup) = restore_home("restore-sidecar");
    // The WAL alone holds order number 90; the main file still says 0.
    let writer = db::open(&backup).expect("open the copy for writing");
    writer
        .set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
    writer
        .execute("UPDATE meta SET value = '90' WHERE key = 'order_no'", [])
        .unwrap();
    drop(writer);
    let wal = PathBuf::from(format!("{}-wal", backup.display()));
    assert!(
        wal.metadata().unwrap().len() > 0,
        "fixture: the WAL holds a commit"
    );
    velody_queue::sys::write_file(
        PathBuf::from(format!("{}-journal", backup.display())),
        b"hot journal",
    )
    .unwrap();
    let before = std::fs::read(&backup).unwrap();
    let committed = std::fs::read(&wal).unwrap();
    let live = std::fs::read(dir.join("queue.db")).unwrap();
    let out = restore_exit(&dir);
    let stderr = restore_stderr(&out);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("copy.db-wal"), "{stderr}");
    assert!(std::fs::read(&wal).unwrap() == committed);
    std::fs::remove_file(&wal).unwrap();
    let out = restore_exit(&dir);
    let stderr = restore_stderr(&out);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("copy.db-journal"), "{stderr}");
    assert!(std::fs::read(&backup).unwrap() == before);
    assert!(std::fs::read(dir.join("queue.db")).unwrap() == live);
    assert!(!dir.join("restore-in-progress").exists());
}
