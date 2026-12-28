//! Reading the text: the lines of an iCalendar and the times written in them.

use super::{Error, NO_FLAGS, Result, pattern};
use crate::py::re::Flags;
use crate::py::text;
use jiff::civil::{Date, DateTime};

/// The lines of a block as `dateutil` unfolds them: empty ones go, one that begins with a space goes on.
pub(super) fn unfold(block: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text::splitlines(block) {
        let ends = text::rstrip(&line);
        if ends.is_empty() {
            continue;
        }
        match (ends.strip_prefix(' '), lines.last_mut()) {
            (Some(more), Some(last)) => last.push_str(more),
            _ => lines.push(line),
        }
    }
    lines
}

fn number(digits: &str) -> Result<i16> {
    digits.chars().try_fold(0_i16, |sum, c| {
        let digit = i16::try_from(text::decimal_digit(c).ok_or(Error::Value)?).map_err(|_wrong| Error::Value)?;
        sum.checked_mul(10).and_then(|sum| sum.checked_add(digit)).ok_or(Error::Value)
    })
}

/// The year, month and day, hour, minute and second; `Value` for a time that no calendar has.
fn civil(parts: [i16; 6]) -> Result<DateTime> {
    let [year, month, day, hour, minute, second] = parts;
    let small = |n: i16| i8::try_from(n).map_err(|_wrong| Error::Value);
    let at = DateTime::new(year, small(month)?, small(day)?, small(hour)?, small(minute)?, small(second)?, 0);
    at.ok().filter(|at| at.year() >= 1).ok_or(Error::Value)
}

/// `strptime` with `%Y%m%d` or `%Y%m%dT%H%M%S`, whose first fitting reading has to take the whole text.
pub(super) fn strptime(value: &str, timed: bool) -> Result<DateTime> {
    let day = pattern!(r"(\d\d\d\d)(1[0-2]|0[1-9]|[1-9])(3[01]|[12]\d|0[1-9]|[1-9]| [1-9])", Flags::IGNORECASE);
    let time = pattern!(
        r"(\d\d\d\d)(1[0-2]|0[1-9]|[1-9])(3[01]|[12]\d|0[1-9]|[1-9]| [1-9])T(2[0-3]|[0-1]\d|\d)([0-5]\d|\d)(6[01]|[0-5]\d|\d)",
        Flags::IGNORECASE
    );
    let found = if timed { time } else { day }.match_(value)?.ok_or(Error::Value)?;
    if found.byte_span(0).is_none_or(|(_, end)| end != value.len()) {
        return Err(Error::Value);
    }
    let mut parts = [0_i16; 6];
    for (group, part) in parts.iter_mut().enumerate() {
        if let Some(digits) = found.group(group.saturating_add(1)) {
            *part = number(text::strip(digits))?;
        }
    }
    civil(parts)
}

/// A date of a rule or of a time zone, which `dateutil.parser` reads: `YYYYMMDD[T[HH[MM[SS]]]][Z]`, and whether it has the `Z`.
/// Its guesses about other writings are not ported.
pub(super) fn free_date(value: &str) -> Result<(DateTime, bool)> {
    let shape = pattern!(r"([0-9]{4})([0-9]{2})([0-9]{2})(?:T(?:([0-9]{2})(?:([0-9]{2})([0-9]{2})?)?)?)?(Z?)", NO_FLAGS);
    let found = shape.fullmatch(text::strip(value))?.ok_or(Error::Guessed)?;
    let zulu = found.group(7) == Some("Z");
    if zulu && found.group(4).is_none() {
        return Err(Error::Guessed);
    }
    let mut parts = [0_i16; 6];
    for (group, part) in parts.iter_mut().enumerate() {
        if let Some(digits) = found.group(group.saturating_add(1)) {
            *part = number(digits)?;
        }
    }
    Ok((civil(parts)?, zulu))
}

/// The first day of a month, where there is one.
pub(super) fn first_of(year: i64, month: i64) -> Result<Date> {
    let date = Date::new(i16::try_from(year).map_err(|_wrong| Error::Value)?, i8::try_from(month).map_err(|_wrong| Error::Value)?, 1);
    date.ok().filter(|date| date.year() >= 1).ok_or(Error::Value)
}
