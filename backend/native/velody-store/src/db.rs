//! What every store does the same: open its database as Python's `sqlite3` does, lay its file, and fail.

use rusqlite::{Connection, ErrorCode, OpenFlags, Params, Row};
use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, UTIME_NOW, utimensat};
use std::fmt;
use std::fs::{self, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;
use velody_logic::editions::{self, StaleReview};
use velody_logic::py::{date::DateError, num::NumError, raised::Raised, re::ReError};

/// `sqlite3.connect(path, timeout=10)`. The SQLite that comes with the crate is built otherwise than the one of this machine, so what
/// Python gets from its build is said here.
pub fn connect(path: &Path) -> rusqlite::Result<Connection> {
    #[expect(clippy::disallowed_methods, reason = "the one open of this crate; every store uses db::connect")]
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(10))?;
    // Ubuntu's SQLite writes zeros over what is deleted: what he has forgotten is gone from the file. The bundled one does that only when told.
    db.pragma_update(None, "secure_delete", true)?;
    // The bundled one is built with foreign keys on, Python's with them off.
    db.pragma_update(None, "foreign_keys", false)?;
    Ok(db)
}

/// `sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=within)`: another's database, only to be read.
pub(crate) fn read_only(path: &Path, within: Duration) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    #[expect(clippy::disallowed_methods, reason = "the one open for reading alone; the stores use this function")]
    let db = Connection::open_with_flags(format!("file:{}?mode=ro", path.display()), flags)?;
    db.busy_timeout(within)?;
    Ok(db)
}

/// `path.parent.mkdir(parents=True, exist_ok=True)`.
pub fn make_parent(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), fs::create_dir_all)
}

/// `path.touch(mode=0o600)`: a file that is there gets the time of now and keeps its mode; one that is not is nobody else's.
pub fn touch_private(path: &Path) -> io::Result<()> {
    let now = Timespec { tv_sec: 0, tv_nsec: UTIME_NOW };
    // By its name: to open and close a database that this process has open elsewhere would drop that connection's locks.
    if utimensat(CWD, path, &Timestamps { last_access: now, last_modification: now }, AtFlags::empty()).is_err() {
        OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path)?;
    }
    Ok(())
}

/// A database that nobody else may read, made before SQLite opens it and kept so; a link is refused.
pub(crate) fn private(path: &Path) -> Result<Connection> {
    if path.is_symlink() {
        return Err(io::Error::other(format!("{} leads elsewhere", path.display())).into());
    }
    if !path.exists() {
        make_parent(path)?;
        // Only when it is new: closing a file takes the locks that SQLite has on it away.
        match OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
            Ok(_) | Err(_) => {}
        }
    }
    if fs::metadata(path)?.permissions().mode() & 0o7777 != 0o600 {
        fs::set_permissions(path, Permissions::from_mode(0o600))?;
    }
    Ok(connect(path)?)
}

/// `[take(row) for row in db.execute(sql, params)]`.
pub(crate) fn rows<T>(
    db: &Connection,
    sql: &str,
    params: impl Params,
    take: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    db.prepare(sql)?.query_map(params, take)?.collect()
}

#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    Files(io::Error),
    /// Stored JSON that is none.
    Json(serde_json::Error),
    /// A stored account of a day that is no object.
    NoObject,
    /// A time that is no number of seconds, or none the calendar has.
    Number(NumError),
    Date(DateError),
    Pattern(ReError),
    /// A `ValueError` of a store's own, with its words.
    Value(String),
    /// A `KeyError`: what is not there.
    Key(&'static str),
    /// What a rule of an edition refuses.
    Edition(editions::Error),
    /// What a rule raises where the Python raises.
    Raised(Raised),
    /// A rule of `velody-logic` whose patterns do not compile.
    Rules(String),
    /// Whoever was asked for something could not give it, in its words.
    Asked(String),
    /// A kept JSON file in which something else stands than the store puts there: the class Python fails with, and what is wrong.
    Kept(&'static str, &'static str),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// The class and the words with which Python says the same failure: they reach a log, and the judge compares them.
    pub fn as_python(&self) -> (&'static str, String) {
        match self {
            Self::Sql(rusqlite::Error::SqliteFailure(failed, said)) => {
                (class(failed.code), said.clone().unwrap_or_else(|| failed.to_string()))
            }
            Self::Sql(rusqlite::Error::SqlInputError { error, msg, .. }) => (class(error.code), msg.clone()),
            Self::Sql(other) => ("Error", other.to_string()),
            Self::Files(error) => ("OSError", error.to_string()),
            Self::Json(error) => ("JSONDecodeError", error.to_string()),
            Self::NoObject => ("TypeError", "object is not a mapping".to_owned()),
            Self::Number(error) => (if matches!(error, NumError::Overflow) { "OverflowError" } else { "ValueError" }, error.to_string()),
            Self::Date(error) => ("ValueError", error.to_string()),
            Self::Pattern(error) => ("error", error.to_string()),
            Self::Value(words) => ("ValueError", words.clone()),
            Self::Key(key) => ("KeyError", format!("'{key}'")),
            Self::Edition(editions::Error::Base64(words)) => ("Error", words.clone()),
            Self::Edition(editions::Error::Refused(words)) => ("ValueError", words.clone()),
            Self::Edition(error) => (error.name(), error.name().to_owned()),
            Self::Raised(Raised::Python(name)) => (name, (*name).to_owned()),
            Self::Raised(Raised::Ours(name, words)) => (name, words.clone()),
            Self::Raised(Raised::Pattern(error)) => ("error", error.to_string()),
            Self::Rules(error) => ("ImportError", error.clone()),
            Self::Asked(words) => ("RuntimeError", words.clone()),
            Self::Kept(class, what) => (class, format!("not as the store writes it: {what}")),
        }
    }
}

/// The class `sqlite3` raises for a result code.
fn class(code: ErrorCode) -> &'static str {
    use ErrorCode as C;
    if matches!(code, C::ConstraintViolation | C::TypeMismatch) {
        "IntegrityError"
    } else if matches!(code, C::DatabaseCorrupt | C::NotADatabase) {
        "DatabaseError"
    } else if matches!(code, C::InternalMalfunction | C::NotFound) {
        "InternalError"
    } else if matches!(code, C::TooBig) {
        "DataError"
    } else if matches!(code, C::ApiMisuse | C::ParameterOutOfRange) {
        "InterfaceError"
    } else {
        "OperationalError"
    }
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (class, words) = self.as_python();
        write!(out, "{class}: {words}")
    }
}

impl std::error::Error for Error {}

macro_rules! from {
    ($($variant:ident($of:ty)),*) => {$(
        impl From<$of> for Error {
            fn from(error: $of) -> Self {
                Self::$variant(error)
            }
        }
    )*};
}
from!(Sql(rusqlite::Error), Files(io::Error), Json(serde_json::Error), Number(NumError), Date(DateError), Pattern(ReError));
from!(Edition(editions::Error), Raised(Raised));

impl From<StaleReview> for Error {
    fn from(stale: StaleReview) -> Self {
        Self::Value(stale.to_string())
    }
}
