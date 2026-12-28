//! Time zones: this one, those the system knows and those a calendar brings along (`dateutil.tz.tzical`).

use super::ical::unfold;
use super::repeat::{Kept, rrulestr};
use super::{Error, Result, pattern, seconds, stamped};
use crate::py::date::{DateTime as PyDateTime, Offset};
use crate::py::re::Flags;
use crate::py::{num, text};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, TimeZone};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const HERE: &str = "Asia/Seoul";

/// `STANDARD` or `DAYLIGHT`: from its onsets on, the zone is `to` seconds off UTC.
struct Part {
    daylight: bool,
    diff: i64,
    to: i64,
    onsets: RefCell<Kept>,
}

/// A zone of a calendar's own.
pub(super) struct Own {
    parts: Vec<Part>,
}

#[derive(Clone)]
pub(super) enum Zone {
    Utc,
    Named(TimeZone),
    Own(Rc<Own>),
}

/// `timedelta` allows a day at most as an offset of a zone.
fn offset(of: i64) -> Result<i64> {
    if of.unsigned_abs() < 86_400 { Ok(of) } else { Err(Error::Value) }
}

impl Own {
    fn part(&self, at: DateTime, fold: bool) -> Result<&Part> {
        if let [only] = self.parts.as_slice() {
            return Ok(only);
        }
        let mut found: Option<(DateTime, &Part)> = None;
        for part in &self.parts {
            let at = if part.diff < 0 && fold { seconds(at, part.diff.saturating_neg())? } else { at };
            if let Some(onset) = part.onsets.try_borrow_mut().map_err(|_wrong| Error::Value)?.before(at)?
                && found.is_none_or(|(last, _)| last < onset)
            {
                found = Some((onset, part));
            }
        }
        // Before the first onset it is the first standard time; with none of those Python falls over its own mistake.
        found.map(|(_, part)| part).or_else(|| self.parts.iter().find(|part| !part.daylight)).ok_or(Error::Type)
    }

    fn utcoffset(&self, at: DateTime, fold: bool) -> Result<i64> {
        offset(self.part(at, fold)?.to)
    }

    fn dst(&self, at: DateTime, fold: bool) -> Result<i64> {
        let part = self.part(at, fold)?;
        if part.daylight { offset(part.diff) } else { Ok(0) }
    }

    /// `dateutil`'s `fromutc`.
    fn wall(&self, utc: DateTime) -> Result<(DateTime, bool)> {
        let delta = self.utcoffset(utc, false)?.saturating_sub(self.dst(utc, false)?);
        let near = seconds(utc, delta)?;
        let wall = seconds(near, self.dst(near, true)?)?;
        let twice = self.utcoffset(wall, false)? != self.utcoffset(wall, true)?;
        Ok((wall, twice && wall.duration_since(utc).as_secs() == delta))
    }
}

impl Zone {
    /// A zone of the system by exactly this name, as `ZoneInfo(name)` finds it.
    pub(super) fn named(name: &str) -> Option<Self> {
        TimeZone::get(name).ok().filter(|zone| zone.iana_name() == Some(name)).map(Self::Named)
    }

    pub(super) fn here() -> Result<Self> {
        Self::named(HERE).ok_or(Error::Os)
    }

    /// Whether Python holds them for one object, so that nothing is converted.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Utc, Self::Utc) => true,
            (Self::Named(one), Self::Named(two)) => one.iana_name() == two.iana_name(),
            (Self::Own(one), Self::Own(two)) => Rc::ptr_eq(one, two),
            _ => false,
        }
    }

    fn utcoffset(&self, at: DateTime, fold: bool) -> Result<i64> {
        match self {
            Self::Utc => Ok(0),
            Self::Named(zone) => Ok(i64::from(
                match zone.to_ambiguous_timestamp(at).offset() {
                    AmbiguousOffset::Unambiguous { offset } => offset,
                    AmbiguousOffset::Gap { before, after } | AmbiguousOffset::Fold { before, after } => {
                        if fold {
                            after
                        } else {
                            before
                        }
                    }
                }
                .seconds(),
            )),
            Self::Own(own) => own.utcoffset(at, fold),
        }
    }

    /// The time this zone shows at `utc`, and whether it shows it for the second time.
    fn wall(&self, utc: DateTime) -> Result<(DateTime, bool)> {
        match self {
            Self::Utc => Ok((utc, false)),
            Self::Named(zone) => {
                let since = utc.duration_since(DateTime::constant(1970, 1, 1, 0, 0, 0, 0));
                let edge = if since.is_negative() { Timestamp::MIN } else { Timestamp::MAX };
                let found = zone.to_offset(Timestamp::from_duration(since).unwrap_or(edge));
                let wall = seconds(utc, i64::from(found.seconds()))?;
                let fold = matches!(zone.to_ambiguous_timestamp(wall).offset(), AmbiguousOffset::Fold { after, .. } if after == found);
                Ok((wall, fold))
            }
            Self::Own(own) => own.wall(utc),
        }
    }

    /// `at.replace(tzinfo=self).astimezone(to)`, without its zone afterwards.
    pub(super) fn convert(&self, at: DateTime, fold: bool, to: &Self) -> Result<(DateTime, bool)> {
        if self.same(to) {
            return Ok((at, fold));
        }
        to.wall(seconds(at, self.utcoffset(at, fold)?.saturating_neg())?)
    }
}

/// A time with an offset as it is on this clock; one without is taken to be of this clock.
pub fn here(at: PyDateTime) -> Result<PyDateTime> {
    let Some(off) = at.offset().map(Offset::duration) else { return Ok(at) };
    let utc = super::add(at.civil(), off.checked_neg().ok_or(Error::Overflow)?)?;
    stamped(Zone::here()?.wall(utc)?.0)
}

/// `+0900` or `-053000` in seconds.
fn parse_offset(value: &str) -> Result<i64> {
    let value = text::strip(value);
    let (sign, digits) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    if value.is_empty() || !matches!(digits.chars().count(), 4 | 6) {
        return Err(Error::Value);
    }
    let pair = |from: i64| -> Result<i64> {
        let part = text::slice_chars(digits, Some(from), from.checked_add(2));
        if part.is_empty() {
            return Ok(0);
        }
        num::int_of(&part).ok().and_then(|n| i64::try_from(n).ok()).ok_or(Error::Value)
    };
    let total = pair(0)?.saturating_mul(3600).saturating_add(pair(2)?.saturating_mul(60)).saturating_add(pair(4)?);
    Ok(total.saturating_mul(sign))
}

#[derive(Default)]
struct Building<'a> {
    kind: &'a str,
    started: bool,
    from: Option<i64>,
    to: Option<i64>,
    lines: Vec<&'a str>,
}

impl Building<'_> {
    fn done(self) -> Result<Part> {
        let (true, Some(from), Some(to)) = (self.started, self.from, self.to) else { return Err(Error::Value) };
        let series = rrulestr(&text::upper(&self.lines.join("\n")), DateTime::constant(1, 1, 1, 0, 0, 0, 0), true)?;
        Ok(Part { daylight: self.kind == "DAYLIGHT", diff: to.saturating_sub(from), to, onsets: RefCell::new(Kept::new(series)) })
    }
}

/// The zones of one `VTIMEZONE` block, refused where `tzical` refuses it.
fn tzical(block: &str, found: &mut Vec<(String, Zone)>) -> Result<()> {
    let lines = unfold(block);
    let mut inside = false;
    let (mut name_of, mut parts) = (None, Vec::new());
    let mut open: Option<Building<'_>> = None;
    for line in &lines {
        let (name, value) = line.split_once(':').ok_or(Error::Value)?;
        let (name, parm) = match name.split_once(';') {
            Some((name, parm)) => (text::upper(name), Some(parm.split(';').next().unwrap_or_default())),
            None => (text::upper(name), None),
        };
        let plain = || if parm.is_none() { Ok(()) } else { Err(Error::Value) };
        if !inside {
            if name == "BEGIN" && value == "VTIMEZONE" {
                (name_of, parts, inside) = (None, Vec::new(), true);
            }
        } else if name == "BEGIN" {
            if !matches!(value, "STANDARD" | "DAYLIGHT") {
                return Err(Error::Value);
            }
            open = Some(Building { kind: value, ..Building::default() });
        } else if name == "END" {
            if value == "VTIMEZONE" {
                let tzid = name_of.take().filter(|tzid: &&str| !tzid.is_empty()).ok_or(Error::Value)?;
                if open.is_some() || parts.is_empty() {
                    return Err(Error::Value);
                }
                found.push((tzid.to_owned(), Zone::Own(Rc::new(Own { parts: std::mem::take(&mut parts) }))));
                inside = false;
            } else {
                parts.push(open.take().filter(|part| part.kind == value).ok_or(Error::Value)?.done()?);
            }
        } else if let Some(part) = &mut open {
            match name.as_str() {
                "DTSTART" => {
                    if line.split_once(':').is_some_and(|(head, _)| head.split(';').skip(1).any(|parm| parm != "VALUE=DATE-TIME")) {
                        return Err(Error::Value);
                    }
                    part.lines.push(line);
                    part.started = true;
                }
                "RRULE" | "RDATE" | "EXRULE" | "EXDATE" => part.lines.push(line),
                "TZOFFSETFROM" => {
                    plain()?;
                    part.from = Some(parse_offset(value)?);
                }
                "TZOFFSETTO" => {
                    plain()?;
                    part.to = Some(parse_offset(value)?);
                }
                "TZNAME" => plain()?,
                "COMMENT" => {}
                _ => return Err(Error::Value),
            }
        } else {
            match name.as_str() {
                "TZID" => {
                    plain()?;
                    name_of = Some(value);
                }
                "TZURL" | "LAST-MODIFIED" | "COMMENT" => {}
                _ => return Err(Error::Value),
            }
        }
    }
    Ok(())
}

/// The time zones the calendar brings along, by the names it gives them (Outlook's are those of Windows), and whether
/// one was refused for a date that `dateutil` might have made something of.
pub(super) fn brought(written: &str) -> Result<(HashMap<String, Zone>, bool)> {
    let blocks = pattern!(r"BEGIN:VTIMEZONE.*?END:VTIMEZONE", Flags::DOTALL);
    let (mut zones, mut guessed) = (HashMap::new(), false);
    for block in blocks.finditer(written)? {
        let mut found = Vec::new();
        match tzical(block.group(0).unwrap_or_default(), &mut found) {
            Ok(()) => zones.extend(found),
            Err(Error::Value) => {}
            Err(Error::Guessed) => guessed = true,
            Err(wrong) => return Err(wrong),
        }
    }
    Ok((zones, guessed))
}
