//! His company calendar from `backend/company_calendar.py`: what stands in the published iCalendar text or in what the
//! account says, and how a day of it is told. Fetching, the files and the account stay out.

mod entries;
mod ical;
mod repeat;
mod views;
mod zones;

pub use entries::{Calendar, Entry, Looked, Property, look, read};
pub(crate) use views::weekday_name;
pub use views::{
    Day, Days, Diary, Near, PLACE_CHARS, PRIVATE, Shown, Span, TITLE_CHARS, Told, UNTITLED, WHOLE_DAY, days_of, edges, entries, on_days,
    plain, spans_of, spoken, when_of,
};
pub use zones::here;

use crate::py::date::{self, DateError};
use crate::py::re::{Flags, Re, ReError};
use jiff::SignedDuration;
use jiff::civil::DateTime;
use std::fmt;

/// What Python raises here; a caller sees the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Value,
    Type,
    Key,
    Index,
    Attribute,
    Overflow,
    Os,
    ZoneNotFound,
    /// A date that iCalendar does not write: `dateutil` would guess what it means, and here it is refused.
    Guessed,
}

impl Error {
    pub const fn py_name(self) -> &'static str {
        match self {
            Self::Value | Self::Guessed => "ValueError",
            Self::Type => "TypeError",
            Self::Key => "KeyError",
            Self::Index => "IndexError",
            Self::Attribute => "AttributeError",
            Self::Overflow => "OverflowError",
            Self::Os => "OSError",
            Self::ZoneNotFound => "ZoneInfoNotFoundError",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.py_name())
    }
}

impl std::error::Error for Error {}

impl From<DateError> for Error {
    fn from(wrong: DateError) -> Self {
        match wrong {
            DateError::Value => Self::Value,
            DateError::Overflow => Self::Overflow,
            DateError::Os => Self::Os,
        }
    }
}

impl From<ReError> for Error {
    fn from(_wrong: ReError) -> Self {
        Self::Value
    }
}

type Result<T, E = Error> = std::result::Result<T, E>;

type Pattern = std::sync::LazyLock<std::result::Result<Re, ReError>>;

macro_rules! pattern {
    ($pattern:expr, $flags:expr) => {{
        static PATTERN: $crate::company_calendar::Pattern = std::sync::LazyLock::new(|| $crate::py::re::Re::new($pattern, $flags));
        PATTERN.as_ref().map_err(|wrong| $crate::company_calendar::Error::from(wrong.clone()))?
    }};
}
use pattern;

const NO_FLAGS: Flags = Flags::EMPTY;

/// `at + by` as Python's `datetime` does it: years 1 to 9999.
fn add(at: DateTime, by: SignedDuration) -> Result<DateTime> {
    at.checked_add(by).ok().filter(|at| at.year() >= 1).ok_or(Error::Overflow)
}

fn seconds(at: DateTime, by: i64) -> Result<DateTime> {
    add(at, SignedDuration::from_secs(by))
}

fn stamped(at: DateTime) -> Result<date::DateTime> {
    Ok(date::DateTime::naive(at)?)
}
