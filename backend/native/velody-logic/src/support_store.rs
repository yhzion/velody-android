//! The rules of what was said around him, from `backend/support_store.py`; what keeps it is `velody-store`.

use crate::py::text;

pub const DAY_S: f64 = 86400.0;
/// With less said than this there is nothing to sum up.
pub const WORTH_CHARS: i64 = 60;

/// Talk of the people there, words for Velody, the words of a song that plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Said,
    Asked,
    Song,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Said => "said",
            Self::Asked => "asked",
            Self::Song => "song",
        }
    }

    /// The kind of that name, or the words Python refuses it with.
    pub fn of(word: &str) -> Result<Self, String> {
        [Self::Said, Self::Asked, Self::Song]
            .into_iter()
            .find(|kind| kind.word() == word)
            .ok_or_else(|| format!("no such kind of line: {}", text::repr_str(word)))
    }
}

/// The `LIKE` pattern (`ESCAPE '\'`) that finds a word as it is, its `%` and `_` too.
pub fn like(word: &str) -> String {
    format!("%{}%", word.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))
}

/// When a card was laid down: what it says, unless it says nothing or zero.
pub fn laid_at(at: Option<f64>, now: f64) -> f64 {
    at.filter(|at| *at != 0.0).unwrap_or(now)
}
