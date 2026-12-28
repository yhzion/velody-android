//! Storage of the queue: what the start refuses, what it keeps serving degraded, and what
//! it never changes on the way (4.6, 10).

use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use velody_queue::auth::{NonceCache, compute_signature, derive_key, hex_encode, signed_text};
use velody_queue::config::{Settings, Times, UnitPrefix};
use velody_queue::db::{self, Database, DbError, DegradedReason};
use velody_queue::sched::Runner;
use velody_queue::server::{AppState, serve};
use velody_queue::sys;

mod support;
use support::TestDir;

const SCHEMA_ONE: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                         INSERT INTO meta VALUES ('order_no', '7');
                         PRAGMA user_version = 1;";

fn schema_one(path: &Path) {
    db::connect_default(path)
        .unwrap()
        .execute_batch(SCHEMA_ONE)
        .unwrap();
}

fn pragma_text(conn: &Connection, sql: &str) -> String {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn mode(path: &Path) -> u32 {
    path.symlink_metadata().unwrap().permissions().mode() & 0o777
}

/// The database and its three sidecars by bytes; `None` where there is no file.
fn family(path: &Path) -> [Option<Vec<u8>>; 4] {
    ["", "-wal", "-shm", "-journal"].map(|suffix| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::read(name) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => panic!("read the database family: {err}"),
        }
    })
}

/// What the opening answers, as one word a caller can compare.
fn opened(result: Result<Database, DbError>) -> String {
    match result {
        Ok(Database::Ready(_)) => "ready".to_owned(),
        Ok(Database::Degraded { reason, .. }) => reason.as_str().to_owned(),
        Err(err) => format!("exit {}: {err}", err.exit_code()),
    }
}

fn drive(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_store-drive"));
    cmd.arg(home).env_clear();
    cmd
}

/// The degraded reason the running door answers with; none when it ended or is ready.
fn door_reason(output: &Output) -> Option<String> {
    if !output.status.success() {
        return None;
    }
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    value["reason"].as_str().map(str::to_owned)
}

#[test]
fn corrupt_sources_are_refused_before_storage_changes() {
    let mut wrong = Vec::new();
    for kind in ["one byte", "truncated header", "bad magic", "unused page"] {
        let home = TestDir::new("storage-corrupt");
        let storage = db::prepare_storage(&home).unwrap();
        schema_one(&storage.db_path);
        let mut bytes = fs::read(&storage.db_path).unwrap();
        match kind {
            "one byte" => bytes.truncate(1),
            "truncated header" => bytes.truncate(99),
            "bad magic" => bytes[0] = b'X',
            // Schema and rows read well, but the header names one page more than any
            // tree or the freelist does: only the check of the whole file sees it.
            "unused page" => {
                let page_size = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
                let pages = u32::from_be_bytes(bytes[28..32].try_into().unwrap());
                bytes.resize(bytes.len().checked_add(page_size).unwrap(), 0);
                bytes[28..32].copy_from_slice(&pages.checked_add(1).unwrap().to_be_bytes());
            }
            _ => panic!("unknown corruption {kind}"),
        }
        sys::write_file(&storage.db_path, bytes).unwrap();
        let before = family(&storage.db_path);
        let state = opened(db::open_database(&storage.db_path, &storage.backups_dir));
        if state != "database_corrupt"
            || family(&storage.db_path) != before
            || storage.backups_dir.read_dir().unwrap().next().is_some()
        {
            wrong.push(format!("{kind}: {state}"));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "corrupt sources must not be backed up or changed"
    );
}

#[test]
fn queue_storage_names_never_authorize_link_targets() {
    let mut wrong = Vec::new();
    for (name, directory) in [
        ("", true),
        ("backups", true),
        ("work", true),
        ("queue.lock", false),
        ("queue.db", false),
        ("queue.db-wal", false),
        ("queue.db-shm", false),
        ("queue.db-journal", false),
    ] {
        for dangling in [false, true] {
            let top = TestDir::new("storage-link");
            let home = top.join("home");
            let target = top.join("target");
            let mut link = home.clone();
            if !name.is_empty() {
                fs::create_dir(&home).unwrap();
                link.push(name);
            }
            let marker = if directory {
                target.join("marker")
            } else {
                target.clone()
            };
            if !dangling {
                if directory {
                    fs::create_dir(&target).unwrap();
                }
                sys::write_file(&marker, b"unrelated").unwrap();
                fs::set_permissions(&target, Permissions::from_mode(0o750)).unwrap();
            }
            symlink(&target, &link).unwrap();
            let refused = db::prepare_storage(&home).is_err_and(|err| {
                err.exit_code() == 2
                    && matches!(&err, DbError::Io(p, _) | DbError::Symlink(p) if p == &link)
            });
            let untouched = if dangling {
                !target.exists()
            } else {
                fs::read(&marker).is_ok_and(|bytes| bytes == b"unrelated")
                    && mode(&target) == 0o750
                    && (!directory || target.read_dir().unwrap().count() == 1)
            };
            let same_link = fs::read_link(&link).as_ref().ok() == Some(&target);
            if !refused || !untouched || !same_link {
                wrong.push(format!(
                    "{name:?}, dangling={dangling}: refused={refused}, untouched={untouched}"
                ));
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "queue storage links must be rejected without touching targets"
    );
}

#[test]
fn startup_names_the_unusable_storage_entry() {
    let home = TestDir::new("storage-entry");
    let backups = home.join("backups");
    sys::write_file(&backups, b"not a directory").unwrap();
    let error = db::prepare_storage(&home)
        .err()
        .unwrap_or_else(|| panic!("a file was accepted as the backups folder"));
    assert_eq!(
        (error.exit_code(), error.to_string()),
        (
            2,
            format!(
                "filesystem error at {}: wrong storage entry type",
                backups.display()
            )
        ),
        "storage diagnostics must identify the entry and the cause"
    );
}

#[test]
fn a_non_unicode_port_is_a_configuration_error() {
    let home = TestDir::new("storage-port");
    let token = home.join("token");
    sys::write_file(&token, b"test-token").unwrap();
    // A home of the test's own beside the live prefix: were the port not refused, the
    // settings would be, before anything binds.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_velody-queue"));
    cmd.env_clear()
        .env("VELODY_QUEUE_HOME", home.join("queue"))
        .env("XDG_RUNTIME_DIR", home.as_os_str())
        .env("VELODY_GATEWAY_TOKEN_FILE", token)
        .env("VELODY_QUEUE_PORT", OsStr::from_bytes(b"port-marker-\xff"));
    let output = sys::output(&mut cmd).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        (
            output.status.code(),
            stderr.contains("not UTF-8"),
            stderr.contains("port-marker-")
        ),
        (Some(2), true, false),
        "a non-Unicode port must exit 2 with a safe diagnostic"
    );
}

#[test]
fn startup_rolls_back_a_hot_journal() {
    let home = TestDir::new("storage-journal");
    let storage = db::prepare_storage(&home).unwrap();
    let source = home.join("source.db");
    let Database::Ready(conn) = db::open_database(&source, &storage.backups_dir).unwrap() else {
        panic!("the source must start healthy");
    };
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE; PRAGMA cache_size = 2;
         CREATE TABLE old (id INTEGER PRIMARY KEY, data BLOB);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 24)
         INSERT INTO old SELECT i, zeroblob(4096) FROM n;
         BEGIN EXCLUSIVE; UPDATE old SET data = randomblob(4096);",
    )
    .unwrap();
    // What a sudden end leaves behind: pages of the write in the file, the old pages in
    // the journal.
    fs::copy(&source, &storage.db_path).unwrap();
    let journal = home.join("queue.db-journal");
    fs::copy(home.join("source.db-journal"), &journal).unwrap();
    conn.execute_batch("ROLLBACK").unwrap();
    drop(conn);
    let rolled_back = match db::open_database(&storage.db_path, &storage.backups_dir) {
        Ok(Database::Ready(conn)) => conn
            .query_row(
                "SELECT count(*) FROM old WHERE data = zeroblob(4096)",
                [],
                |row| row.get::<_, i64>(0),
            )
            .ok(),
        Ok(Database::Degraded { .. }) | Err(_) => None,
    };
    assert_eq!(
        (rolled_back, journal.exists()),
        (Some(24), false),
        "a hot rollback journal must not brick startup"
    );
}

#[test]
fn a_future_wal_header_is_refused_without_sidecars() {
    let home = TestDir::new("storage-future-wal");
    let storage = db::prepare_storage(&home).unwrap();
    schema_one(&storage.db_path);
    let conn = db::open(&storage.db_path).unwrap();
    conn.execute_batch("PRAGMA user_version = 3;").unwrap();
    drop(conn);
    let before = family(&storage.db_path);
    let header = before[0].as_ref().unwrap();
    assert_eq!(
        (&header[18..20], &header[60..64]),
        (&[2_u8, 2][..], &3_i32.to_be_bytes()[..])
    );
    assert_eq!(&before[1..], &[None, None, None]);
    let code = db::open_database(&storage.db_path, &storage.backups_dir)
        .err()
        .map(|err| err.exit_code());
    assert_eq!(
        (
            code,
            family(&storage.db_path) == before,
            storage.backups_dir.read_dir().unwrap().count()
        ),
        (Some(3), true, 0),
        "refusing a future schema must leave the WAL file set untouched"
    );
}

/// The answer of `/v1/health` from a service of this process that opened the database
/// itself: the status, and the degraded reason when the status is 503.
async fn health(storage: &db::Storage, home: &Path) -> (Option<u16>, Option<String>) {
    let database = db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
    let slow = Duration::from_secs(5);
    let settings = Settings {
        home: home.to_owned(),
        runtime: home.to_owned(),
        xdg_runtime: home.to_owned(),
        prefix: UnitPrefix::parse("vqt-storage").unwrap(),
        worker_dir: None,
        python: "python3".into(),
        memory_max: "1G".into(),
        episodes: home.to_owned(),
        helper: home.join("velody-queue"),
        times: Times {
            settle_every: slow,
            launch_limit: slow,
            stop_escalate: 5,
            runtime_max: 1800,
            timeout_stop: 10,
            stray_every: slow,
            disk_recheck: slow,
            sweep_every: slow,
            backup_check: slow,
        },
        prepare_full: false,
        test_config: None,
    };
    let runner = Runner::new(
        settings,
        storage,
        Arc::new(Mutex::new(database)),
        Arc::default(),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let key = derive_key(b"storage-test-key");
    let state = AppState {
        key,
        port: addr.port(),
        nonces: Arc::new(Mutex::new(NonceCache::new(16))),
        runner,
    };
    let shutdown = Arc::new(Notify::new());
    let server = sys::task(serve(
        listener,
        state,
        Arc::clone(&shutdown),
        slow,
        Duration::from_millis(100),
    ));
    let time = sys::now_secs().to_string();
    let nonce = "0123456789abcdef0123456789abcdef";
    let sig = hex_encode(&compute_signature(
        &key,
        &signed_text("GET", "/v1/health", &time, nonce, b""),
    ));
    let request = format!(
        "GET /v1/health HTTP/1.1\r\nHost: {addr}\r\nX-Velody-Time: {time}\r\nX-Velody-Nonce: {nonce}\r\nAuthorization: Velody-Queue {sig}\r\nConnection: close\r\n\r\n"
    );
    let answer = tokio::time::timeout(Duration::from_secs(2), async {
        let mut client = TcpStream::connect(addr).await?;
        client.write_all(request.as_bytes()).await?;
        let mut response = String::new();
        client.read_to_string(&mut response).await?;
        Ok::<_, std::io::Error>(response)
    })
    .await;
    shutdown.notify_one();
    server.await.unwrap();
    let response = answer.unwrap().unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head
        .split_ascii_whitespace()
        .nth(1)
        .and_then(|text| text.parse().ok());
    let reason = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value["reason"].as_str().map(str::to_owned));
    (status, reason)
}

#[tokio::test]
async fn unreadable_queue_records_never_pass_health() {
    let mut wrong = Vec::new();
    for damage in [
        "DROP TABLE stray_limits",
        "UPDATE meta SET value = 'not a counter' WHERE key = 'gap_seq'",
    ] {
        let home = TestDir::new("storage-records");
        let storage = db::prepare_storage(&home).unwrap();
        let Database::Ready(conn) =
            db::open_database(&storage.db_path, &storage.backups_dir).unwrap()
        else {
            panic!("the source must start healthy");
        };
        // Rollback mode, so that a write of the start would show in the one file.
        conn.execute_batch(
            "PRAGMA journal_mode = DELETE; UPDATE meta SET value = 'old' WHERE key = 'boot_id';",
        )
        .unwrap();
        conn.execute_batch(damage).unwrap();
        assert_eq!(pragma_text(&conn, "PRAGMA quick_check"), "ok");
        drop(conn);
        let before = family(&storage.db_path);
        let (status, reason) = health(&storage, &home).await;
        if status != Some(503)
            || reason.as_deref() != Some(DegradedReason::DatabaseCorrupt.as_str())
            || family(&storage.db_path) != before
            || home.join("backups").read_dir().unwrap().next().is_some()
        {
            wrong.push(format!("{damage}: HTTP {status:?}, {reason:?}"));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "unreadable queue state must serve degraded without a database write"
    );
}

/// A fault library for one child: file creation of `GUARD_STORAGE_TARGET` fails with
/// `GUARD_STORAGE_ERRNO` (the probe of the opening fails alike when a sidecar is the
/// target). `GUARD_STORAGE_FIXED_TIME` freezes the wall clock of the child and
/// `GUARD_STORAGE_INTERRUPT` ends it on its first write into a pre-migration copy.
/// No mount, root or filled disk is needed for a full disk or a sudden end.
fn create_fault_library(dir: &Path) -> PathBuf {
    let path = dir.join("fault.c");
    sys::write_file(
        &path,
        r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static int fault(const char *path, int flags) {
    if (!(flags & O_CREAT)) return 0;
    const char *name = strrchr(path, '/');
    name = name ? name + 1 : path;
    const char *target = getenv("GUARD_STORAGE_TARGET");
    if (!target) return 0;
    if (!strcmp(target, "pre-migration-")) {
        if (strncmp(name, target, strlen(target))) return 0;
    } else if (strcmp(name, target) && strcmp(name, "probe-open")) {
        return 0;
    }
    errno = atoi(getenv("GUARD_STORAGE_ERRNO"));
    return 1;
}

#define WRAP(symbol) \
int symbol(const char *path, int flags, ...) { \
    int (*real)(const char *, int, ...) = dlsym(RTLD_NEXT, #symbol); \
    if (fault(path, flags)) return -1; \
    if (!(flags & O_CREAT)) return real(path, flags); \
    va_list args; va_start(args, flags); \
    int mode = va_arg(args, int); va_end(args); \
    return real(path, flags, mode); \
}
WRAP(open)
WRAP(open64)

int clock_gettime(clockid_t clock, struct timespec *ts) {
    int (*real)(clockid_t, struct timespec *) = dlsym(RTLD_NEXT, "clock_gettime");
    if (clock != CLOCK_REALTIME || !getenv("GUARD_STORAGE_FIXED_TIME")) return real(clock, ts);
    ts->tv_sec = 1767225600;
    ts->tv_nsec = 0;
    return 0;
}

static void interrupt(int fd) {
    if (!getenv("GUARD_STORAGE_INTERRUPT")) return;
    char link[32], path[4096];
    int digits = snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    if (digits < 0 || (size_t)digits >= sizeof link) return;
    ssize_t n = readlink(link, path, sizeof path - 1);
    if (n < 0) return;
    path[n] = '\0';
    const char *leaf = strrchr(path, '/');
    if (leaf && !strncmp(leaf + 1, "pre-migration-", 14) && strstr(leaf, ".part")) {
        kill(getpid(), SIGKILL);
    }
}

#define WRAP_WRITE(symbol, offset) \
ssize_t symbol(int fd, const void *buf, size_t count, offset pos) { \
    ssize_t (*real)(int, const void *, size_t, offset) = dlsym(RTLD_NEXT, #symbol); \
    ssize_t written = real(fd, buf, count, pos); \
    if (written > 0) interrupt(fd); \
    return written; \
}
WRAP_WRITE(pwrite, off_t)
WRAP_WRITE(pwrite64, off64_t)
"#,
    )
    .unwrap();
    let library = dir.join("fault.so");
    let mut cc = Command::new("cc");
    cc.args(["-shared", "-fPIC"])
        .arg(path)
        .arg("-o")
        .arg(&library);
    assert!(sys::status(&mut cc).unwrap().success());
    library
}

fn drive_with_fault(home: &Path, library: &Path, target: &str, errno: &str) -> Output {
    sys::output(
        drive(home)
            .env("LD_PRELOAD", library)
            .env("GUARD_STORAGE_TARGET", target)
            .env("GUARD_STORAGE_ERRNO", errno),
    )
    .unwrap()
}

#[test]
fn a_pre_migration_copy_is_whole_uniquely_named_and_enospc_is_disk_full() {
    let shim = TestDir::new("storage-backup-shim");
    let library = create_fault_library(&shim);

    // 28 is ENOSPC: nothing is published or migrated, and the start says disk_full.
    let full = TestDir::new("storage-backup-full");
    let path = full.join("queue.db");
    schema_one(&path);
    let before = family(&path);
    let output = drive_with_fault(&full, &library, "pre-migration-", "28");
    assert_eq!(
        (
            door_reason(&output).as_deref(),
            family(&path) == before,
            full.join("backups").read_dir().unwrap().count()
        ),
        (Some("disk_full"), true, 0),
        "backup ENOSPC must preserve the source and report disk_full"
    );

    // Two migrations in one frozen second; the second ends while its copy is written.
    let home = TestDir::new("storage-backup-second");
    let path = home.join("queue.db");
    let backups = home.join("backups");
    let migrate = |interrupt: bool| {
        let mut cmd = drive(&home);
        cmd.env("LD_PRELOAD", &library)
            .env("GUARD_STORAGE_FIXED_TIME", "1");
        if interrupt {
            cmd.env("GUARD_STORAGE_INTERRUPT", "1");
        }
        sys::output(&mut cmd).unwrap()
    };
    let published = || {
        let mut copies: Vec<_> = backups
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|copy| copy.extension() == Some(OsStr::new("db")))
            .collect();
        copies.sort_unstable();
        copies
    };
    schema_one(&path);
    assert!(migrate(false).status.success());
    let first = [backups.join("pre-migration-20260101-000000.db")];
    assert_eq!(published(), first);
    let first_bytes = fs::read(&first[0]).unwrap();

    fs::remove_file(&path).unwrap();
    schema_one(&path);
    db::connect_default(&path)
        .unwrap()
        .execute_batch("UPDATE meta SET value = '8' WHERE key = 'order_no'")
        .unwrap();
    let before = family(&path);
    assert_eq!(
        migrate(true).status.signal(),
        Some(9),
        "the copy was interrupted"
    );
    assert_eq!(published(), first, "an interrupted copy is not published");
    assert_eq!(
        family(&path),
        before,
        "an interrupted copy migrates nothing"
    );
    assert!(migrate(false).status.success());
    let second = backups.join("pre-migration-20260101-000000-1.db");
    assert_eq!(
        published(),
        [second.clone(), first[0].clone()],
        "copies of one second have distinct names"
    );
    assert_eq!(fs::read(&first[0]).unwrap(), first_bytes);
    assert_eq!(
        backups.read_dir().unwrap().count(),
        2,
        "the retry removes the scratch"
    );
    let mut orders: Vec<String> = [second, first[0].clone()]
        .into_iter()
        .map(|copy| {
            let conn = db::connect(&copy, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(pragma_text(&conn, "PRAGMA quick_check"), "ok");
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(version, 1);
            pragma_text(&conn, "SELECT value FROM meta WHERE key = 'order_no'")
        })
        .collect();
    orders.sort_unstable();
    assert_eq!(
        orders,
        ["7", "8"],
        "each copy holds the source it was made of"
    );
}

#[test]
fn wal_sidecar_open_errors_distinguish_full_disk_from_permissions() {
    let shim = TestDir::new("storage-wal-shim");
    let library = create_fault_library(&shim);
    let mut wrong = Vec::new();
    // 28 is ENOSPC, 13 EACCES and 30 EROFS: only the first is a full disk.
    for name in ["queue.db-wal", "queue.db-shm"] {
        for (errno, expected) in [("28", Some("disk_full")), ("13", None), ("30", None)] {
            let home = TestDir::new("storage-wal-error");
            let output = drive_with_fault(&home, &library, name, errno);
            if door_reason(&output).as_deref() != expected
                || output.status.code() != Some(if expected.is_some() { 0 } else { 2 })
            {
                wrong.push(format!(
                    "{name}, errno={errno}: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "only ENOSPC during sidecar creation must keep startup degraded"
    );
}
