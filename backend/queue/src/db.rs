use rusqlite::config::DbConfig;
use rusqlite::{Connection, Error as SqlError, OpenFlags};
use std::fs::{self, File, OpenOptions, Permissions};
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;

use crate::store;
use crate::{degraded, helpers::ENOSPC};

pub const SCHEMA_VERSION: i64 = 2;

/// The one place a SQLite connection is opened with explicit flags (an unguarded
/// open skipped the header and flag checks).
#[expect(
    clippy::disallowed_methods,
    reason = "the one SQLite connection open; every caller uses db::connect"
)]
pub fn connect(path: impl AsRef<Path>, flags: OpenFlags) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, flags)
}

/// The one place a plain SQLite connection is opened (read-write, create, URI).
#[expect(
    clippy::disallowed_methods,
    reason = "the one plain SQLite connection open; every caller uses db::connect_default"
)]
pub fn connect_default(path: impl AsRef<Path>) -> rusqlite::Result<Connection> {
    Connection::open(path)
}
const BUSY_TIMEOUT: Duration = Duration::from_secs(1);
pub(crate) const O_NOFOLLOW: i32 = 0o400_000;
pub(crate) const O_NONBLOCK: i32 = 0o4000;
pub(crate) const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
const DATABASE_FILES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// An error of the start. `Corrupt`, and a disk-full error of SQLite or of the system,
/// keep the service up degraded; every other kind ends it with `exit_code`.
#[derive(Debug, Error)]
pub enum DbError {
    #[error("database is corrupt: {0}")]
    Corrupt(String),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] SqlError),
    #[error("filesystem error at {0}: {1}")]
    Io(PathBuf, #[source] std::io::Error),
    #[error("database schema {0} is newer than the supported {1}")]
    FutureSchema(i64, i64),
    #[error("queue.lock is held by another instance")]
    Locked,
    #[error("path {0} is a symbolic link")]
    Symlink(PathBuf),
    #[error("restore-in-progress stands in {0}: a restore is not finished; run restore again")]
    Marker(PathBuf),
    #[error("no free name for a backup in {0}")]
    NoBackupName(PathBuf),
    #[error("the copy was refused: {0}")]
    CopyRefused(&'static str),
    #[error(transparent)]
    Store(#[from] store::Error),
}

impl DbError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::FutureSchema(..) => 3,
            Self::Locked => 5,
            Self::Corrupt(_)
            | Self::Sqlite(_)
            | Self::Io(..)
            | Self::Symlink(_)
            | Self::Marker(_)
            | Self::NoBackupName(_)
            | Self::CopyRefused(_)
            | Self::Store(_) => 2,
        }
    }
}

/// An error of the file system, with the path it happened at.
trait At<T> {
    fn at(self, path: impl AsRef<Path>) -> Result<T, DbError>;
}
impl<T> At<T> for std::io::Result<T> {
    fn at(self, path: impl AsRef<Path>) -> Result<T, DbError> {
        self.map_err(|source| DbError::Io(path.as_ref().to_owned(), source))
    }
}

/// Why the database cannot be used. The service stays up and answers 503.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DegradedReason {
    DatabaseCorrupt,
    DiskFull,
    /// A full disk prevented initialization of a queue that did not yet exist.
    DiskFullBeforeInitialization,
}

impl DegradedReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DatabaseCorrupt => "database_corrupt",
            Self::DiskFull | Self::DiskFullBeforeInitialization => "disk_full",
        }
    }

    pub(crate) fn advice(self) -> &'static str {
        match self {
            Self::DiskFull | Self::DiskFullBeforeInitialization => {
                "free space on the filesystem; the service tries again by itself"
            }
            Self::DatabaseCorrupt => {
                "the service does not retry; stop it and restore a backup (design 10, Restore and going back)"
            }
        }
    }

    pub(crate) fn recheck(self) -> Option<Recheck> {
        match self {
            Self::DatabaseCorrupt => None,
            Self::DiskFull => Some(Recheck::Existing),
            Self::DiskFullBeforeInitialization => Some(Recheck::Initialize),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Recheck {
    Existing,
    Initialize,
}

enum Opening {
    Startup,
    Recheck(Recheck),
}

pub enum Database {
    Ready(Connection),
    /// `cause` is what was found when the database was given up.
    Degraded {
        reason: DegradedReason,
        cause: String,
    },
}

impl Database {
    /// The connection, unless the database is degraded.
    pub fn ready(&mut self) -> Option<&mut Connection> {
        match self {
            Database::Ready(conn) => Some(conn),
            Database::Degraded { .. } => None,
        }
    }
}

pub struct Storage {
    pub db_path: PathBuf,
    pub backups_dir: PathBuf,
    /// Held as long as the service runs: the one writer.
    _lock: File,
}

/// Why a SQLite statement failed, as far as the service tells faults apart: a busy
/// database is waited for or refused, a full disk and a corrupt one degrade the
/// service (4.6). The one classification, used by the opening and by the store.
pub enum Fault {
    Busy,
    DiskFull,
    Corrupt,
    Other,
}

pub fn fault(err: &SqlError) -> Fault {
    use rusqlite::{ErrorCode, ffi};
    if let SqlError::SqliteFailure(e, _) | SqlError::SqlInputError { error: e, .. } = err {
        match e.extended_code.get() {
            // The queue executes fixed SQL. A missing table or column is not retryable.
            ffi::SQLITE_ERROR
            | ffi::SQLITE_IOERR_READ
            | ffi::SQLITE_IOERR_SHORT_READ
            | ffi::SQLITE_IOERR_IN_PAGE => return Fault::Corrupt,
            _ => {}
        }
    }
    match err.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Fault::Busy,
        Some(ErrorCode::DiskFull | ErrorCode::SystemIoFailure) => Fault::DiskFull,
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Fault::Corrupt,
        _ => Fault::Other,
    }
}

/// The one place an opening error is sorted: a full disk or a corrupt database keeps the
/// service up, degraded; anything else ends the start.
fn degrade(db_path: &Path, err: DbError, recheck: Recheck) -> Result<Database, DbError> {
    use rusqlite::ErrorCode::{CannotOpen, ReadOnly};
    let disk_full = match recheck {
        Recheck::Existing => DegradedReason::DiskFull,
        Recheck::Initialize => DegradedReason::DiskFullBeforeInitialization,
    };
    let reason = match &err {
        DbError::Corrupt(_) | DbError::Store(store::Error::Corrupt(_)) => {
            DegradedReason::DatabaseCorrupt
        }
        DbError::Store(store::Error::DiskFull) => disk_full,
        DbError::Sqlite(sql) | DbError::Store(store::Error::Sqlite(sql)) => match fault(sql) {
            Fault::DiskFull => disk_full,
            Fault::Corrupt => DegradedReason::DatabaseCorrupt,
            // SQLite retries a failed WAL/SHM create read-only and can lose ENOSPC.
            // Only an ENOSPC write in the same directory distinguishes it from rights.
            Fault::Other
                if matches!(sql.sqlite_error_code(), Some(CannotOpen | ReadOnly))
                    && degraded::probe(
                        db_path.parent().unwrap_or(Path::new(".")),
                        "probe-open",
                    )
                    .is_err_and(|e| e.raw_os_error() == Some(ENOSPC)) =>
            {
                disk_full
            }
            Fault::Busy | Fault::Other => return Err(err),
        },
        DbError::Io(_, err) if err.raw_os_error() == Some(ENOSPC) => disk_full,
        DbError::Io(..)
        | DbError::FutureSchema(..)
        | DbError::Locked
        | DbError::Symlink(_)
        | DbError::Marker(_)
        | DbError::NoBackupName(_)
        | DbError::CopyRefused(_)
        | DbError::Store(_) => return Err(err),
    };
    Ok(Database::Degraded {
        reason,
        cause: err.to_string(),
    })
}

pub fn open_database(db_path: &Path, backups_dir: &Path) -> Result<Database, DbError> {
    open_database_inner(db_path, backups_dir, Opening::Startup, connect_queue)
}

pub(crate) fn reopen_database(
    db_path: &Path,
    backups_dir: &Path,
    recheck: Recheck,
) -> Result<Database, DbError> {
    open_database_inner(
        db_path,
        backups_dir,
        Opening::Recheck(recheck),
        connect_queue,
    )
}

fn open_database_inner(
    db_path: &Path,
    backups_dir: &Path,
    opening: Opening,
    connect: impl FnOnce(&Path) -> Result<Connection, DbError>,
) -> Result<Database, DbError> {
    let files = match check_database_files(db_path) {
        Ok(files) => files,
        Err(err) => {
            let recheck = match opening {
                Opening::Startup => Recheck::Existing,
                Opening::Recheck(recheck) => recheck,
            };
            return degrade(db_path, err, recheck);
        }
    };
    // Only grant initialization on recheck if we found no database before writing.
    let recheck = if files.len == 0 && !matches!(opening, Opening::Recheck(Recheck::Existing)) {
        Recheck::Initialize
    } else {
        Recheck::Existing
    };
    match open_inner(db_path, backups_dir, opening, files, connect) {
        Ok(conn) => match write_boot_id(&conn) {
            Ok(()) => Ok(Database::Ready(conn)),
            Err(err) => {
                // The schema is already committed, even though this opening failed.
                drop(conn);
                degrade(db_path, err, Recheck::Existing)
            }
        },
        Err(err) => degrade(db_path, err, recheck),
    }
}

fn connect_queue(db_path: &Path) -> Result<Connection, DbError> {
    Ok(connect(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?)
}

/// Open the database with one connection. The first 100 bytes of the file are looked at
/// before anything is opened. Then the connection, read-write, looks at it with the
/// checkpoint on close off, so giving up writes nothing; a `-journal` or `-wal` a sudden
/// end left is recovered by SQLite. Validate and back up an older file before enabling
/// checkpoints, changing journal mode, migrating and writing `boot_id`.
fn open_inner(
    db_path: &Path,
    backups_dir: &Path,
    opening: Opening,
    files: DatabaseFiles,
    connect: impl FnOnce(&Path) -> Result<Connection, DbError>,
) -> Result<Connection, DbError> {
    let len = files.len;
    if len == 0 {
        // SQLite can discard these files when there is no main database to recover.
        // If the main name is absent, creating it ourselves would turn a lost file into
        // SQLite's zero-page case and discard a journal whose origin is not established.
        let sidecar = if files.wal {
            Some("-wal")
        } else if files.journal
            && (!files.present || !initial_journal(&beside(db_path, "-journal"))?)
        {
            Some("-journal")
        } else {
            None
        };
        if let Some(sidecar) = sidecar {
            return Err(DbError::Corrupt(format!(
                "{db_path:?} is missing or empty with a nonempty {sidecar} sidecar"
            )));
        }
        if matches!(opening, Opening::Recheck(Recheck::Existing)) {
            return Err(DbError::Corrupt(format!(
                "{db_path:?} is missing or empty on recovery"
            )));
        }
    }
    for path in DATABASE_FILES.map(|suffix| beside(db_path, suffix)) {
        correct_mode(&path)?;
    }
    if len > 0 {
        // The first 100 bytes of the file, read before anything is opened: too short, or
        // without the magic, is `Corrupt`; a `user_version` above ours is `FutureSchema`.
        let mut head = [0u8; 100];
        let file = open_private(db_path, false)?;
        if file.read_at(&mut head, 0).at(db_path)? < 100 || &head[..16] != b"SQLite format 3\0" {
            return Err(DbError::Corrupt(format!("{db_path:?} is not a database")));
        }
        let bytes = [head[60], head[61], head[62], head[63]];
        let version = i64::from(i32::from_be_bytes(bytes));
        if version > SCHEMA_VERSION {
            return Err(DbError::FutureSchema(version, SCHEMA_VERSION));
        }
    } else {
        // The file is made here, empty and 0600: SQLite never makes it with another mode.
        drop(open_private(db_path, true)?);
    }
    let mut conn = connect(db_path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    conn.execute_batch("PRAGMA secure_delete = ON;")?;
    let version = if len > 0 {
        // SQLite sees the committed version in the WAL even if the header is older.
        let version = schema_version(&conn)?;
        // The file can have been truncated since we read its header.
        if matches!(opening, Opening::Recheck(Recheck::Existing))
            && one::<i64>(&conn, "PRAGMA page_count")? == 0
        {
            return Err(DbError::Corrupt(format!(
                "{db_path:?} became empty on recovery"
            )));
        }
        let check: String = one(&conn, "PRAGMA quick_check")?;
        if check != "ok" {
            return Err(DbError::Corrupt(format!("quick_check says {check}")));
        }
        // 4.6: everything of our own is read here, before anything is written.
        store::check(&conn, version)?;
        if version < SCHEMA_VERSION {
            match opening {
                Opening::Startup => crate::backup::pre_migration(&conn, backups_dir)?,
                Opening::Recheck(_) => {
                    crate::backup::pre_migration_without_pruning(&conn, backups_dir)?;
                }
            }
        }
        version
    } else {
        0
    };
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    apply_pragmas(&conn)?;
    if version < SCHEMA_VERSION {
        migrate(&mut conn)?;
    }
    Ok(conn)
}

/// Make the folders of the data dir, refuse symbolic links among the files of the queue,
/// and take `queue.lock`.
pub fn prepare_storage(data_dir: &Path) -> Result<Storage, DbError> {
    let (backups_dir, work_dir) = (data_dir.join("backups"), data_dir.join("work"));
    let db_path = data_dir.join("queue.db");
    let missing = storage_entry(data_dir, fs::Metadata::is_dir)?.is_none();
    for folder in [&backups_dir, &work_dir] {
        storage_entry(folder, fs::Metadata::is_dir)?;
    }
    storage_entry(&data_dir.join("queue.lock"), fs::Metadata::is_file)?;
    check_database_files(&db_path)?;
    if missing {
        ensure_dir(data_dir)?;
    }
    let lock = take_lock(data_dir)?;
    if fs::symlink_metadata(data_dir.join(crate::restore::MARKER)).is_ok() {
        return Err(DbError::Marker(data_dir.to_owned()));
    }
    ensure_dir(data_dir)?;
    ensure_dir(&backups_dir)?;
    ensure_dir(&work_dir)?;
    Ok(Storage {
        db_path,
        backups_dir,
        _lock: lock,
    })
}

/// The one writer's lock on `queue.lock`; the folder must already exist.
pub(crate) fn take_lock(data_dir: &Path) -> Result<File, DbError> {
    let lock_path = data_dir.join("queue.lock");
    let lock = open_private(&lock_path, true)?;
    lock.try_lock().map_err(|err| match err {
        std::fs::TryLockError::WouldBlock => DbError::Locked,
        std::fs::TryLockError::Error(err) => DbError::Io(lock_path, err),
    })?;
    Ok(lock)
}

/// A read-write connection with the pragmas of design 10. The busy timeout is set first,
/// so a short lock held by another program is waited for.
pub fn open(path: &Path) -> Result<Connection, DbError> {
    let conn = crate::db::connect_default(path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    apply_pragmas(&conn)?;
    Ok(conn)
}

fn apply_pragmas(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "PRAGMA secure_delete = ON;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;
         PRAGMA wal_autocheckpoint = 1000;
         PRAGMA journal_size_limit = 67108864;",
    )?;
    Ok(())
}

/// The first value of the first row of `sql`.
fn one<T: rusqlite::types::FromSql>(conn: &Connection, sql: &str) -> Result<T, DbError> {
    Ok(conn.query_row(sql, [], |row| row.get(0))?)
}

fn schema_version(conn: &Connection) -> Result<i64, DbError> {
    let version = one(conn, "PRAGMA user_version")?;
    if version > SCHEMA_VERSION {
        return Err(DbError::FutureSchema(version, SCHEMA_VERSION));
    }
    if version < 0 {
        return Err(DbError::Corrupt(format!("unsupported schema {version}")));
    }
    Ok(version)
}

/// A new or empty database gets `meta` as well. Keep an existing schema 1's rows;
/// the new tables, missing counters and version commit together (design 10).
pub(crate) fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let version = schema_version(conn)?;
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.transaction()?;
    if version == 0 {
        tx.execute_batch(SCHEMA_1)?;
    }
    tx.execute_batch(SCHEMA_2)?;
    tx.commit()?;
    Ok(())
}

/// The original declaration, also used to recognize a schema 1 file.
pub(crate) const SCHEMA_1: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)";

/// Migration 2: the tables of section 10 other than `meta`.
const SCHEMA_2: &str = "
CREATE TABLE jobs (id TEXT PRIMARY KEY, seq INTEGER NOT NULL UNIQUE, order_no INTEGER NOT NULL, kind TEXT NOT NULL, strict INTEGER NOT NULL,
  request TEXT NOT NULL, title TEXT NOT NULL, device TEXT NOT NULL, gpu INTEGER, match_key TEXT NOT NULL, replaces TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued','starting','running','awaiting_user','retry_wait','cancelling','uncertain',
  'succeeded','failed','cancelled','declined','unanswered','expired','replaced','unknown')),
  version INTEGER NOT NULL, revision INTEGER NOT NULL, restored INTEGER NOT NULL DEFAULT 0,
  admitted_at TEXT NOT NULL, age_deadline TEXT, approval_deadline TEXT, uncertain_deadline TEXT, retry_at TEXT,
  never_ran INTEGER NOT NULL DEFAULT 0, current_attempt INTEGER NOT NULL DEFAULT 0,
  cancel_at TEXT, stop_sent_at TEXT, stop_escalated_at TEXT, ended_at TEXT,
  told_at TEXT, retry_of TEXT UNIQUE REFERENCES jobs(id), replaced_by TEXT, restore_question INTEGER NOT NULL DEFAULT 0, resolved TEXT,
  last_code TEXT, result TEXT, result_state TEXT NOT NULL);
CREATE TABLE order_keys (key TEXT PRIMARY KEY, body_hash TEXT NOT NULL, answer TEXT NOT NULL, at TEXT NOT NULL,
  job TEXT NOT NULL REFERENCES jobs(id));
CREATE TABLE attempts (job TEXT NOT NULL REFERENCES jobs(id), n INTEGER NOT NULL, kind TEXT NOT NULL, effect_n INTEGER,
  unit TEXT NOT NULL, boot_id TEXT NOT NULL, revision INTEGER NOT NULL, dispatched_at TEXT NOT NULL, claim TEXT, outcome TEXT,
  exit_result TEXT, exit_code TEXT, exit_status TEXT, result TEXT, receipt TEXT, launched_at TEXT, recorded_at TEXT, PRIMARY KEY (job, n));
CREATE TABLE effects (job TEXT NOT NULL REFERENCES jobs(id), n INTEGER NOT NULL, payload_hash TEXT NOT NULL,
  receiver TEXT NOT NULL, keyed INTEGER NOT NULL, state TEXT NOT NULL, approved_at TEXT, receiver_key TEXT, attempt_n INTEGER,
  dispatched_at TEXT, receipt_at TEXT, resolved TEXT, PRIMARY KEY (job, n));
CREATE TABLE slots (resource TEXT PRIMARY KEY, job TEXT NOT NULL REFERENCES jobs(id), attempt_n INTEGER NOT NULL, since TEXT NOT NULL);
CREATE TABLE news (seq INTEGER PRIMARY KEY AUTOINCREMENT, job TEXT NOT NULL REFERENCES jobs(id), state TEXT NOT NULL,
  at TEXT NOT NULL, applied TEXT NOT NULL, told INTEGER NOT NULL DEFAULT 0);
CREATE TABLE stray_limits (unit TEXT PRIMARY KEY, invocation TEXT NOT NULL, due_at TEXT NOT NULL);
CREATE INDEX news_at ON news(at);
CREATE INDEX news_job ON news(job);
CREATE INDEX order_keys_job ON order_keys(job);
CREATE INDEX slots_job ON slots(job);
CREATE TRIGGER jobs_terminal BEFORE UPDATE ON jobs WHEN OLD.state IN ('succeeded','failed','cancelled','declined','unanswered','expired','replaced','unknown') AND NEW.state <> OLD.state BEGIN SELECT RAISE(ABORT, 'terminal'); END;
INSERT OR IGNORE INTO meta VALUES ('order_no', '0');
INSERT OR IGNORE INTO meta VALUES ('gap_seq', '0');
PRAGMA user_version = 2;
";

fn write_boot_id(conn: &Connection) -> Result<(), DbError> {
    let boot = fs::read_to_string(BOOT_ID).at(BOOT_ID)?;
    conn.execute(
        "INSERT INTO meta VALUES ('boot_id', ?1) ON CONFLICT DO UPDATE SET value = excluded.value",
        [boot.trim()],
    )?;
    Ok(())
}

impl Database {
    /// 4.6: a ready database is given up; true when it was. The connection is closed
    /// without a checkpoint, so giving up writes nothing.
    pub(crate) fn degrade(&mut self, reason: DegradedReason, cause: &str) -> bool {
        let Database::Ready(conn) = self else {
            return false;
        };
        if let Err(error) = conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true) {
            tracing::warn!("the database could not be told to close without checkpoint: {error}");
        }
        *self = Database::Degraded {
            reason: match reason {
                DegradedReason::DiskFullBeforeInitialization => DegradedReason::DiskFull,
                DegradedReason::DatabaseCorrupt | DegradedReason::DiskFull => reason,
            },
            cause: cause.to_owned(),
        };
        true
    }
}

/// Missing entries may be created. Inspect the name itself, including dangling links.
fn storage_entry(
    path: &Path,
    valid: fn(&fs::Metadata) -> bool,
) -> Result<Option<fs::Metadata>, DbError> {
    match fs::symlink_metadata(path) {
        Ok(md) if md.is_symlink() => Err(DbError::Symlink(path.to_owned())),
        Ok(md) if valid(&md) => Ok(Some(md)),
        Ok(_) => Err(DbError::Io(
            path.to_owned(),
            std::io::Error::other("wrong storage entry type"),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(DbError::Io(path.to_owned(), e)),
    }
}

/// SQLite discards the rollback journal of a first transaction on a zero-page file.
/// Inspect only the original page count, without changing the journal or its mode.
fn initial_journal(path: &Path) -> Result<bool, DbError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK | O_NOFOLLOW)
        .open(path)
        .at(path)?;
    if !file.metadata().at(path)?.is_file() {
        return Err(DbError::Io(
            path.to_owned(),
            std::io::Error::other("not a regular file"),
        ));
    }
    let mut pages = [0u8; 4];
    match file.read_exact_at(&mut pages, 16) {
        Ok(()) => Ok(u32::from_be_bytes(pages) == 0),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(DbError::Io(path.to_owned(), e)),
    }
}

struct DatabaseFiles {
    len: u64,
    wal: bool,
    present: bool,
    journal: bool,
}

/// Recovery reopens the database without repeating storage preparation. Check all
/// sidecars before changing any mode or letting SQLite recover a hot journal.
fn check_database_files(db_path: &Path) -> Result<DatabaseFiles, DbError> {
    if let Some(parent) = db_path.parent() {
        storage_entry(parent, fs::Metadata::is_dir)?;
    }
    let mut files = DatabaseFiles {
        len: 0,
        wal: false,
        present: false,
        journal: false,
    };
    for suffix in DATABASE_FILES {
        let entry = storage_entry(&beside(db_path, suffix), fs::Metadata::is_file)?;
        if suffix.is_empty() {
            files.present = entry.is_some();
            files.len = entry.map_or(0, |md| md.len());
        } else if matches!(suffix, "-wal" | "-journal") && entry.is_some_and(|md| md.len() > 0) {
            if suffix == "-wal" {
                files.wal = true;
            } else {
                files.journal = true;
            }
        }
    }
    Ok(files)
}

/// Make the folder, 0700 whether it is new or was broader.
fn ensure_dir(path: &Path) -> Result<(), DbError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(path).at(path)?;
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)
        .at(path)?;
    if !dir.metadata().at(path)?.is_dir() {
        return Err(DbError::Io(
            path.to_owned(),
            std::io::Error::other("not a directory"),
        ));
    }
    dir.set_permissions(Permissions::from_mode(0o700))
        .at(path)?;
    Ok(())
}

/// Open a file without following a symlink and make it 0600; with `create` a missing file
/// is made empty.
pub(crate) fn open_private(path: &Path, create: bool) -> Result<File, DbError> {
    let mut options = OpenOptions::new();
    options.read(true).write(create).create(create);
    options.mode(0o600).custom_flags(O_NOFOLLOW | O_NONBLOCK);
    let file = options.open(path).at(path)?;
    if !file.metadata().at(path)?.is_file() {
        return Err(DbError::Io(
            path.to_owned(),
            std::io::Error::other("not a regular file"),
        ));
    }
    file.set_permissions(Permissions::from_mode(0o600))
        .at(path)?;
    Ok(file)
}

/// An existing regular file becomes 0600.
fn correct_mode(path: &Path) -> Result<(), DbError> {
    if fs::symlink_metadata(path).is_ok_and(|md| md.is_file()) {
        open_private(path, false)?;
    }
    Ok(())
}

fn beside(db_path: &Path, suffix: &str) -> PathBuf {
    let mut text = db_path.as_os_str().to_owned();
    text.push(suffix);
    text.into()
}

#[test]
fn a_failed_counter_seed_rolls_back_the_whole_migration() {
    let mut conn = connect_default(":memory:").unwrap();
    conn.execute_batch(SCHEMA_1).unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 1;
         CREATE TEMP TRIGGER block_gap BEFORE INSERT ON meta WHEN NEW.key = 'gap_seq'
         BEGIN SELECT RAISE(ABORT, 'no gap'); END;",
    )
    .unwrap();
    let error = migrate(&mut conn).unwrap_err();
    assert!(error.to_string().contains("no gap"), "{error}");
    assert_eq!(schema_version(&conn).unwrap(), 1);
    assert_eq!(one::<i64>(&conn, "SELECT count(*) FROM meta").unwrap(), 0);
    store::check(&conn, 1).unwrap();
    conn.execute_batch("DROP TRIGGER block_gap").unwrap();
    migrate(&mut conn).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), 2);
    store::check(&conn, 2).unwrap();
}

#[cfg(test)]
mod guard_storage {
    use super::*;

    #[test]
    fn opening_distinguishes_unreadable_pages_from_full_writes() {
        use rusqlite::ffi;

        let cases = [
            ffi::SQLITE_IOERR_READ,
            ffi::SQLITE_IOERR_SHORT_READ,
            ffi::SQLITE_IOERR_IN_PAGE,
            ffi::SQLITE_IOERR_WRITE,
            ffi::SQLITE_IOERR,
            ffi::SQLITE_FULL,
        ];
        let reasons = cases.map(|code| {
            let error = DbError::Sqlite(SqlError::SqliteFailure(ffi::Error::new(code), None));
            match degrade(Path::new("queue.db"), error, Recheck::Existing) {
                Ok(Database::Degraded { reason, .. }) => Some(reason),
                Ok(Database::Ready(_)) | Err(_) => None,
            }
        });
        use DegradedReason::{DatabaseCorrupt, DiskFull};
        assert_eq!(
            reasons,
            [
                DatabaseCorrupt,
                DatabaseCorrupt,
                DatabaseCorrupt,
                DiskFull,
                DiskFull,
                DiskFull,
            ]
            .map(Some),
            "unreadable pages must not take the disk_full recovery path"
        );
    }
}

#[test]
fn an_empty_or_missing_database_preserves_recovery_sidecars() {
    for empty in [false, true] {
        for suffix in ["-wal", "-journal"] {
            let home = crate::helpers::test_folder("orphan-sidecar");
            let storage = prepare_storage(&home).unwrap();
            if empty {
                crate::sys::write_file(&storage.db_path, "").unwrap();
            }
            let sidecar = beside(&storage.db_path, suffix);
            let shm = beside(&storage.db_path, "-shm");
            crate::sys::write_file(&sidecar, "recovery bytes").unwrap();
            crate::sys::write_file(&shm, "index bytes").unwrap();

            assert!(matches!(
                open_database(&storage.db_path, &storage.backups_dir).unwrap(),
                Database::Degraded {
                    reason: DegradedReason::DatabaseCorrupt,
                    ..
                }
            ));
            assert_eq!(fs::read(&sidecar).unwrap(), b"recovery bytes");
            assert_eq!(fs::read(&shm).unwrap(), b"index bytes");
            if empty {
                assert_eq!(fs::read(&storage.db_path).unwrap(), b"");
            } else {
                assert!(!storage.db_path.exists());
            }
            fs::remove_file(shm).unwrap();
            fs::remove_file(sidecar).unwrap();
            assert!(matches!(
                open_database(&storage.db_path, &storage.backups_dir).unwrap(),
                Database::Ready(_)
            ));
        }
    }
}

#[test]
fn recovery_migration_keeps_published_backups() {
    let home = crate::helpers::test_folder("recovery-migration");
    let storage = prepare_storage(&home).unwrap();
    let old = connect_default(&storage.db_path).unwrap();
    old.execute_batch(SCHEMA_1).unwrap();
    old.execute_batch("PRAGMA user_version = 1;").unwrap();
    drop(old);
    let copies: Vec<_> = (1..=8)
        .map(|day| {
            storage
                .backups_dir
                .join(format!("queue-2026010{day}-000000.db"))
        })
        .collect();
    for path in &copies {
        fs::copy(&storage.db_path, path).unwrap();
    }

    let mut database =
        reopen_database(&storage.db_path, &storage.backups_dir, Recheck::Existing).unwrap();
    assert_eq!(
        schema_version(database.ready().unwrap()).unwrap(),
        SCHEMA_VERSION
    );
    let migration = fs::read_dir(&storage.backups_dir)
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| {
            entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"pre-migration-")
        })
        .unwrap();
    let backup = connect(migration.path(), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(schema_version(&backup).unwrap(), 1);
    assert!(copies.iter().all(|path| path.is_file()));
}

#[test]
fn a_full_disk_before_initialization_recovers_on_recheck() {
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    let home = crate::helpers::test_folder("first-start-full");
    let storage = prepare_storage(&home).unwrap();
    let database = open_database_inner(
        &storage.db_path,
        &storage.backups_dir,
        Opening::Startup,
        |path| {
            let mut conn = connect_queue(path)?;
            // Force a failed first write without committing a page or relying on a full filesystem.
            conn.execute_batch("PRAGMA max_page_count = 1;")?;
            migrate(&mut conn)?;
            Ok(conn)
        },
    )
    .unwrap();
    assert!(matches!(
        database,
        Database::Degraded {
            reason: DegradedReason::DiskFullBeforeInitialization,
            ..
        }
    ));
    assert_eq!(fs::metadata(&storage.db_path).unwrap().len(), 0);

    let database = Arc::new(Mutex::new(database));
    let _watch = crate::test_watch::WatchStop::start(Arc::default(), |stopping, back| {
        degraded::watch(
            Arc::clone(&database),
            storage.db_path.clone(),
            storage.backups_dir.clone(),
            home.join("run"),
            Duration::from_millis(10),
            stopping,
            back,
        )
        .unwrap()
    });
    let deadline = Instant::now().checked_add(Duration::from_secs(2)).unwrap();
    while Instant::now() < deadline {
        let ready = database.lock().unwrap().ready().is_some();
        if ready {
            break;
        }
        crate::sys::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        schema_version(database.lock().unwrap().ready().unwrap()).unwrap(),
        SCHEMA_VERSION
    );
}
