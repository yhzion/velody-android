use rusqlite::config::DbConfig;
use rusqlite::{Connection, Error as SqlError, OpenFlags};
use std::fs::{self, File, OpenOptions, Permissions};
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use thiserror::Error;

pub const SCHEMA_VERSION: i64 = 1;
pub const BUSY_TIMEOUT_MS: i64 = 5_000;
/// How often a degraded database is reported, and opened again after a full disk.
pub const RECOVERY_INTERVAL: Duration = Duration::from_secs(60);
const O_NOFOLLOW: i32 = 0o400_000;
const ENOSPC: i32 = 28;
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
/// The entries of the data dir that must not be symbolic links.
const ENTRIES: [&str; 6] = [
    "backups",
    "work",
    "queue.lock",
    "queue.db",
    "queue.db-wal",
    "queue.db-shm",
];
const DATABASE_FILES: [&str; 3] = ["", "-wal", "-shm"];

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
    #[error("no free name for a backup in {0}")]
    NoBackupName(PathBuf),
}

impl DbError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::FutureSchema(..) => 3,
            Self::Locked => 5,
            _ => 2,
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
}

impl DegradedReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DatabaseCorrupt => "database_corrupt",
            Self::DiskFull => "disk_full",
        }
    }

    fn advice(self) -> &'static str {
        match self {
            Self::DiskFull => "free space on the filesystem; the service tries again by itself",
            Self::DatabaseCorrupt => {
                "the service does not retry; stop it and restore a backup (design 10, Restore and going back)"
            }
        }
    }
}

pub enum Database {
    Ready(Connection),
    /// `cause` is what was found when the database was given up.
    Degraded {
        reason: DegradedReason,
        cause: String,
    },
}

pub struct Storage {
    pub db_path: PathBuf,
    pub backups_dir: PathBuf,
    /// Held as long as the service runs: the one writer.
    _lock: File,
}

/// The one place an opening error is sorted: a full disk or a corrupt database keeps the
/// service up, degraded; anything else ends the start.
fn degrade(err: DbError) -> Result<Database, DbError> {
    use rusqlite::ErrorCode;
    let reason = match &err {
        DbError::Corrupt(_) => DegradedReason::DatabaseCorrupt,
        DbError::Sqlite(sql) => match sql.sqlite_error_code() {
            Some(ErrorCode::DiskFull | ErrorCode::SystemIoFailure) => DegradedReason::DiskFull,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                DegradedReason::DatabaseCorrupt
            }
            _ => return Err(err),
        },
        DbError::Io(_, err) if err.raw_os_error() == Some(ENOSPC) => DegradedReason::DiskFull,
        _ => return Err(err),
    };
    Ok(Database::Degraded {
        reason,
        cause: err.to_string(),
    })
}

pub fn open_database(db_path: &Path, backups_dir: &Path) -> Result<Database, DbError> {
    open_inner(db_path, backups_dir)
        .map(Database::Ready)
        .or_else(degrade)
}

/// Open the database with one connection. The first 100 bytes of the file are looked at
/// before anything is opened. Then the connection, read-write, looks at it with the
/// checkpoint on close off, so giving up writes nothing; a `-journal` or `-wal` a sudden
/// end left is rolled back by SQLite. Good: checkpoint back, backup, pragmas, then
/// migration and `boot_id` on this connection.
fn open_inner(db_path: &Path, backups_dir: &Path) -> Result<Connection, DbError> {
    reject_symlinks(DATABASE_FILES.map(|suffix| beside(db_path, suffix)))?;
    for path in DATABASE_FILES.map(|suffix| beside(db_path, suffix)) {
        correct_mode(&path)?;
    }
    let len = fs::metadata(db_path).map_or(0, |md| md.len());
    let mut version = 0;
    if len > 0 {
        // The first 100 bytes of the file, read before anything is opened: too short, or
        // without the magic, is `Corrupt`; a `user_version` above ours is `FutureSchema`.
        let mut head = [0u8; 100];
        let file = open_private(db_path, false)?;
        if file.read_at(&mut head, 0).at(db_path)? < 100 || &head[..16] != b"SQLite format 3\0" {
            return Err(DbError::Corrupt(format!("{db_path:?} is not a database")));
        }
        let bytes = [head[60], head[61], head[62], head[63]];
        version = i64::from(i32::from_be_bytes(bytes));
        if version > SCHEMA_VERSION {
            return Err(DbError::FutureSchema(version, SCHEMA_VERSION));
        }
    } else {
        // The file is made here, empty and 0600: SQLite never makes it with another mode.
        drop(open_private(db_path, true)?);
    }
    let mut conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch(&format!("PRAGMA busy_timeout = {BUSY_TIMEOUT_MS}"))?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    if len > 0 {
        version = one(&conn, "PRAGMA user_version")?;
        if version > SCHEMA_VERSION {
            return Err(DbError::FutureSchema(version, SCHEMA_VERSION));
        }
        let check: String = one(&conn, "PRAGMA quick_check")?;
        if check != "ok" {
            return Err(DbError::Corrupt(format!("quick_check says {check}")));
        }
        let has_meta = conn.prepare("PRAGMA table_info(meta)")?.exists([])?;
        if version == SCHEMA_VERSION && !has_meta {
            return Err(DbError::Corrupt("no table meta at schema version 1".into()));
        }
    }
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    if len > 0 && version < SCHEMA_VERSION {
        backup_before_migration(&conn, backups_dir)?;
    }
    apply_pragmas(&conn)?;
    if version < SCHEMA_VERSION {
        migrate(&mut conn)?;
    }
    write_boot_id(&conn)?;
    Ok(conn)
}

/// Make the folders of the data dir, refuse symbolic links among the files of the queue,
/// and take `queue.lock`.
pub fn prepare_storage(data_dir: &Path) -> Result<Storage, DbError> {
    let (backups_dir, work_dir) = (data_dir.join("backups"), data_dir.join("work"));
    let (lock_path, db_path) = (data_dir.join("queue.lock"), data_dir.join("queue.db"));
    reject_symlinks(ENTRIES.map(|entry| data_dir.join(entry)))?;
    ensure_dir(data_dir)?;
    ensure_dir(&backups_dir)?;
    ensure_dir(&work_dir)?;
    let lock = open_private(&lock_path, true)?;
    lock.try_lock().map_err(|err| match err {
        std::fs::TryLockError::WouldBlock => DbError::Locked,
        std::fs::TryLockError::Error(err) => DbError::Io(lock_path.to_owned(), err),
    })?;
    Ok(Storage {
        db_path,
        backups_dir,
        _lock: lock,
    })
}

/// A read-write connection with the pragmas of design 10. The busy timeout is set first,
/// so a short lock held by another program is waited for.
pub fn open(path: &Path) -> Result<Connection, DbError> {
    let conn = Connection::open(path)?;
    conn.execute_batch(&format!("PRAGMA busy_timeout = {BUSY_TIMEOUT_MS}"))?;
    apply_pragmas(&conn)?;
    Ok(conn)
}

fn apply_pragmas(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA wal_autocheckpoint = 1000;
         PRAGMA journal_size_limit = 67108864;",
    )?;
    Ok(())
}

/// The first value of the first row of `sql`.
fn one<T: rusqlite::types::FromSql>(conn: &Connection, sql: &str) -> Result<T, DbError> {
    Ok(conn.query_row(sql, [], |row| row.get(0))?)
}

/// Migration 1 is one transaction: the `meta` table and `PRAGMA user_version = 1`.
fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         PRAGMA user_version = 1;",
    )?;
    tx.commit()?;
    Ok(())
}

fn write_boot_id(conn: &Connection) -> Result<(), DbError> {
    let boot = fs::read_to_string(BOOT_ID).at(BOOT_ID)?;
    conn.execute(
        "INSERT INTO meta VALUES ('boot_id', ?1) ON CONFLICT DO UPDATE SET value = excluded.value",
        [boot.trim()],
    )?;
    Ok(())
}

/// The backup before a migration: `VACUUM INTO` a private `.part`, synced, then renamed to
/// a name that is free and the folder synced. A leftover `.part` is discarded first.
fn backup_before_migration(conn: &Connection, backups_dir: &Path) -> Result<(), DbError> {
    for entry in fs::read_dir(backups_dir).at(backups_dir)?.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "part") {
            let _ = fs::remove_file(&path);
        }
    }
    let stamp: String = one(conn, "SELECT strftime('%Y%m%d-%H%M%S', 'now')")?;
    let stem = format!("pre-migration-{stamp}");
    let part = backups_dir.join(format!("{stem}.db.part"));
    let name = |n: usize| {
        backups_dir.join(if n == 0 {
            format!("{stem}.db")
        } else {
            format!("{stem}-{n}.db")
        })
    };
    let copied = (|| -> Result<(), DbError> {
        drop(open_private(&part, true)?);
        conn.execute(
            &format!(
                "VACUUM INTO '{}'",
                part.display().to_string().replace('\'', "''")
            ),
            [],
        )?;
        open_private(&part, false)?.sync_all().at(&part)?;
        let dest = (0..1000)
            .map(name)
            .find(|dest| dest.try_exists().is_ok_and(|exists| !exists))
            .ok_or_else(|| DbError::NoBackupName(backups_dir.to_owned()))?;
        fs::rename(&part, &dest).at(&part)?;
        let dir = File::open(backups_dir).at(backups_dir)?;
        dir.sync_all().at(backups_dir)?;
        Ok(())
    })();
    if copied.is_err() {
        let _ = fs::remove_file(&part);
    }
    copied
}

/// While the database is degraded, say why every `interval`. After a full disk the whole
/// opening runs again each time, and a good connection makes it `Ready`; a corrupt
/// database is left alone.
pub fn watch_degraded(
    database: Arc<Mutex<Database>>,
    db_path: PathBuf,
    backups_dir: PathBuf,
    interval: Duration,
) {
    std::thread::spawn(move || {
        let lock = || database.lock().unwrap_or_else(PoisonError::into_inner);
        let path = db_path.display();
        loop {
            let (reason, cause) = match &*lock() {
                Database::Ready(_) => return,
                Database::Degraded { reason, cause } => (*reason, cause.clone()),
            };
            tracing::error!(
                "database {path} is degraded ({}): {cause}; {}; next report in {interval:?}",
                reason.as_str(),
                reason.advice()
            );
            if reason == DegradedReason::DiskFull {
                match open_database(&db_path, &backups_dir) {
                    Ok(found) => {
                        let recovered = matches!(found, Database::Ready(_));
                        *lock() = found;
                        if recovered {
                            tracing::info!("database {path} is open again; serving");
                            return;
                        }
                    }
                    Err(err) => tracing::error!(
                        "opening {path} failed: {err}; degraded, next try in {interval:?}"
                    ),
                }
            }
            std::thread::sleep(interval);
        }
    });
}

/// One of `paths` being a symbolic link ends the start, naming it.
fn reject_symlinks(paths: impl IntoIterator<Item = PathBuf>) -> Result<(), DbError> {
    for path in paths {
        if fs::symlink_metadata(&path).is_ok_and(|md| md.file_type().is_symlink()) {
            return Err(DbError::Symlink(path));
        }
    }
    Ok(())
}

/// Make the folder, 0700 whether it is new or was broader.
fn ensure_dir(path: &Path) -> Result<(), DbError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(path).at(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700)).at(path)?;
    Ok(())
}

/// Open a file without following a symlink and make it 0600; with `create` a missing file
/// is made empty.
fn open_private(path: &Path, create: bool) -> Result<File, DbError> {
    let mut options = OpenOptions::new();
    options.read(true).write(create).create(create);
    options.mode(0o600).custom_flags(O_NOFOLLOW);
    let file = options.open(path).at(path)?;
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
