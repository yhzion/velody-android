//! What the mind is told before anything he says (`answer.SYSTEM`).

use crate::speech;
use serde::Deserialize;
use std::borrow::Cow;
use std::sync::LazyLock;

/// What the boss's agent can do its work with, and what nobody can do yet (`means.py`, as the mind reads it).
#[derive(Deserialize)]
struct Means {
    does: Vec<String>,
    missing: Vec<String>,
}

static SYSTEM: LazyLock<Option<String>> = LazyLock::new(|| {
    let means: Means = serde_json::from_str(include_str!("means.json")).ok()?;
    let wit = speech::part("Expressions");
    let wit = wit.iter().map(|row| row.split(" | ").next().unwrap_or(row)).collect::<Vec<_>>().join(", ");
    Some(
        include_str!("system.txt")
            .replace("{wit}", &wit)
            .replace("{means}", &means.does.join("; "))
            .replace("{missing}", &means.missing.join(", ")),
    )
});

/// What it is told besides when his company calendar can be read. Without one it never hears of this.
static CALENDAR: LazyLock<Option<Vec<(String, String)>>> = LazyLock::new(|| serde_json::from_str(include_str!("calendar.json")).ok());

/// `None` when a text that is built in cannot be read.
#[must_use]
pub fn system(calendar: bool) -> Option<Cow<'static, str>> {
    let text = SYSTEM.as_deref()?;
    if !calendar {
        return Some(Cow::Borrowed(text));
    }
    let text = CALENDAR.as_ref()?.iter().fold(text.to_owned(), |text, (place, more)| text.replacen(place, more, 1));
    Some(Cow::Owned(text))
}
