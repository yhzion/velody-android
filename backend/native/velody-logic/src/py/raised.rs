//! What a rule raises where the Python raises, and the patterns that rules keep.

use super::date::DateError;
use super::re::ReError;

#[derive(Debug)]
pub enum Raised {
    /// An exception of Python's own, by its name.
    Python(&'static str),
    /// An exception class of ours (or of the standard library's modules), with its words.
    Ours(&'static str, String),
    Pattern(ReError),
}

pub type Result<T, E = Raised> = std::result::Result<T, E>;

impl From<ReError> for Raised {
    fn from(wrong: ReError) -> Self {
        Self::Pattern(wrong)
    }
}

impl From<DateError> for Raised {
    fn from(wrong: DateError) -> Self {
        Self::Python(wrong.py_exception())
    }
}

/// A pattern of a rule, compiled once. For use where `?` gives a `Raised` or a `ReError`.
macro_rules! re {
    ($pattern:expr) => {{
        static RE: std::sync::LazyLock<Result<$crate::py::re::Re, $crate::py::re::ReError>> =
            std::sync::LazyLock::new(|| $crate::py::re::Re::new($pattern, $crate::py::re::Flags::EMPTY));
        RE.as_ref().map_err(Clone::clone)?
    }};
}
pub(crate) use re;
