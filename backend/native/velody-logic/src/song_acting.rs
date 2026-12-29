//! The names of Velody's feelings, read from the page's own file so that a prompt never offers what the page does not
//! have; from `backend/stage/song_acting.py`.

use crate::py::re::{Flags, Re, ReError};
use std::fmt;
use std::sync::LazyLock;

/// Where the Python raises.
#[derive(Debug)]
pub enum Fault {
    Pattern(ReError),
    /// `IndexError`: the page's file holds no such object.
    Missing,
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pattern(why) => write!(out, "{why}"),
            Self::Missing => out.write_str("the page's file holds no such object"),
        }
    }
}

impl std::error::Error for Fault {}

impl From<ReError> for Fault {
    fn from(why: ReError) -> Self {
        Self::Pattern(why)
    }
}

/// What stands between the braces of `export const NAME = {` (`_object`).
pub fn object<'a>(text: &'a str, name: &str) -> Result<&'a str, Fault> {
    let (_, after) = text.split_once(&format!("export const {name} = {{")).ok_or(Fault::Missing)?;
    Ok(after.split_once("\n};").map_or(after, |(body, _)| body))
}

/// The feelings she can show, in one line (`feelings`), of the text of the page's `face.js`.
pub fn feelings(face: &str) -> Result<String, Fault> {
    static NAMED: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"(?m)^  ([a-z]+): \{ at:", Flags::EMPTY));
    let named = NAMED.as_ref().map_err(Clone::clone)?;
    let found = named.finditer(object(face, "EMOTIONS")?)?;
    Ok(found.iter().filter_map(|found| found.group(1)).collect::<Vec<_>>().join(" "))
}
