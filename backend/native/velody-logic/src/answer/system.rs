//! What the mind is told before anything he says (`answer.SYSTEM`).

use crate::{means, speech};
use std::borrow::Cow;
use std::sync::LazyLock;

static SYSTEM: LazyLock<String> = LazyLock::new(|| {
    let wit = speech::part("Expressions");
    let wit = wit.iter().map(|row| row.split(" | ").next().unwrap_or(row)).collect::<Vec<_>>().join(", ");
    include_str!("system.txt").replace("{wit}", &wit).replace("{means}", &means::for_mind()).replace("{missing}", &means::missing())
});

/// What it is told besides when his company calendar can be read. Without one it never hears of this.
static CALENDAR: LazyLock<Option<Vec<(String, String)>>> = LazyLock::new(|| serde_json::from_str(include_str!("calendar.json")).ok());

/// `None` when a text that is built in cannot be read.
#[must_use]
pub fn system(calendar: bool) -> Option<Cow<'static, str>> {
    let text = SYSTEM.as_str();
    if !calendar {
        return Some(Cow::Borrowed(text));
    }
    let text = CALENDAR.as_ref()?.iter().fold(text.to_owned(), |text, (place, more)| text.replacen(place, more, 1));
    Some(Cow::Owned(text))
}
