//! The entries of a published calendar: one `VEVENT` each, and the series they stand for.

use super::ical::strptime;
use super::repeat::{between, rrulestr};
use super::views::{Days, PLACE_CHARS, PRIVATE, Span, TITLE_CHARS, Told, UNTITLED, edges, on_days, plain};
use super::zones::{Zone, brought};
use super::{Error, NO_FLAGS, Result, add, pattern, stamped};
use crate::py::date::{Date, DateTime as PyDateTime};
use crate::py::re::Flags;
use crate::py::text;
use jiff::SignedDuration;
use jiff::civil::DateTime;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const DAY: SignedDuration = SignedDuration::from_hours(24);
const DAY_BEFORE: SignedDuration = SignedDuration::from_hours(-24);
/// The longest `timedelta` of Python, in seconds.
const LONGEST: i128 = 999_999_999 * 86_400 + 86_399;

/// The value of one line and the zone its `TZID` names, empty when it names none.
#[derive(Default)]
pub struct Property {
    pub zone: String,
    pub value: String,
}

/// One `VEVENT`. Times are those of its own zone until `here` tells them as they are on this clock.
pub struct Entry {
    zones: Rc<HashMap<String, Zone>>,
    fields: HashMap<String, Property>,
    out: Vec<Property>,
    whole: bool,
    zone: Zone,
    start: DateTime,
    lasts: SignedDuration,
}

impl Entry {
    /// One that was read before and is on this clock.
    pub fn made(fields: HashMap<String, Property>, out: Vec<Property>, whole: bool, start: PyDateTime, lasts_seconds: i64) -> Result<Self> {
        let lasts = SignedDuration::from_secs(lasts_seconds);
        Ok(Self { zones: Rc::default(), fields, out, whole, zone: Zone::here()?, start: start.civil(), lasts })
    }

    fn read(block: &str, zones: Rc<HashMap<String, Zone>>) -> Result<Self> {
        let alarm = pattern!(r"BEGIN:VALARM.*?END:VALARM", Flags::DOTALL);
        let line = pattern!(r#"([A-Za-z-]+)((?:;[A-Za-z-]+=(?:"[^"]*"|[^";:]*))*):(.*)"#, NO_FLAGS);
        let parm = pattern!(r#";([^=;]+=(?:"[^"]*"|[^";:]*))"#, NO_FLAGS);
        let (mut fields, mut out) = (HashMap::new(), Vec::new());
        for row in text::splitlines(&alarm.sub("", block)?) {
            let Some(found) = line.fullmatch(&row)? else { continue };
            let (name, about, value) =
                (text::upper(found.group(1).unwrap_or_default()), found.group(2).unwrap_or_default(), found.group(3).unwrap_or_default());
            let mut zone = "";
            for part in parm.finditer(about)? {
                if let Some(("TZID", named)) = part.group(1).and_then(|part| part.split_once('=')) {
                    zone = named.trim_matches('"');
                }
            }
            if name == "EXDATE" {
                out.extend(value.split(',').map(|one| Property { zone: zone.to_owned(), value: one.to_owned() }));
            } else {
                fields.entry(name).or_insert_with(|| Property { zone: zone.to_owned(), value: value.to_owned() });
            }
        }
        let start = fields.get("DTSTART").ok_or(Error::Key)?;
        let whole = text::strip(&start.value).chars().count() == 8;
        let zone = zone_of(&zones, &start.zone, &start.value)?;
        let mut entry = Self { zones, fields, out, whole, zone, start: DateTime::default(), lasts: SignedDuration::ZERO };
        let start = entry.fields.get("DTSTART").ok_or(Error::Key)?;
        entry.start = entry.own(&start.zone, &start.value)?.0;
        entry.lasts = entry.length()?;
        Ok(entry)
    }

    fn text(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", |property| text::strip(&property.value))
    }

    /// A time in this entry's own zone; a day begins at midnight. Whether that zone shows it for the second time.
    fn own(&self, zone: &str, value: &str) -> Result<(DateTime, bool)> {
        let value = text::strip(value);
        if value.chars().count() == 8 {
            return Ok((strptime(value, false)?, false));
        }
        let at = strptime(value.trim_end_matches('Z'), true)?;
        zone_of(&self.zones, zone, value)?.convert(at, false, &self.zone)
    }

    fn length(&self) -> Result<SignedDuration> {
        if let Some(end) = self.fields.get("DTEND") {
            return Ok(self.own(&end.zone, &end.value)?.0.duration_since(self.start).max(SignedDuration::ZERO));
        }
        let long = pattern!(r"P(?:(\d+)W)?(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:\d+S)?)?", NO_FLAGS);
        let Some(found) = long.fullmatch(self.text("DURATION"))? else { return Ok(if self.whole { DAY } else { SignedDuration::ZERO }) };
        let mut total = 0_i128;
        for (group, unit) in [(1, 7 * 86_400), (2, 86_400), (3, 3600), (4, 60)] {
            let mut count = 0_i128;
            for c in found.group(group).unwrap_or_default().chars() {
                let digit = text::decimal_digit(c).ok_or(Error::Value)?;
                count = count.saturating_mul(10).saturating_add(i128::from(digit));
            }
            total = total.saturating_add(count.saturating_mul(unit));
        }
        if total > LONGEST {
            return Err(Error::Overflow);
        }
        Ok(SignedDuration::from_secs(i64::try_from(total).map_err(|_wrong| Error::Overflow)?))
    }

    fn here(&self, at: DateTime, fold: bool) -> Result<DateTime> {
        if self.whole {
            return Ok(at);
        }
        Ok(self.zone.convert(at, fold, &Zone::here()?)?.0)
    }

    /// Which one of a series it takes the place of.
    fn stands_for(&self) -> Result<Option<(&str, DateTime)>> {
        let Some(instead) = self.fields.get("RECURRENCE-ID") else { return Ok(None) };
        let (at, fold) = self.own(&instead.zone, &instead.value)?;
        Ok(Some((self.text("UID"), self.here(at, fold)?)))
    }

    fn end_of_series(&self, value: &str) -> Result<DateTime> {
        if value.chars().count() == 8 {
            add(self.own("", value)?.0, DAY.saturating_sub(SignedDuration::from_secs(1)))
        } else if value.ends_with('Z') {
            Ok(self.own("", value)?.0)
        } else {
            strptime(value, true)
        }
    }

    /// The `UNTIL` of a rule as this entry's own time.
    pub fn until(&self, value: &str) -> Result<PyDateTime> {
        stamped(self.end_of_series(value)?)
    }

    fn begins(&self, first: DateTime, last: DateTime) -> Result<Vec<DateTime>> {
        let rule = text::upper(self.text("RRULE"));
        let after = add(add(first, self.lasts.checked_neg().ok_or(Error::Overflow)?)?, DAY_BEFORE)?;
        let before = add(last, DAY)?;
        if rule.is_empty() {
            return Ok(if after <= self.start && self.start <= before { vec![self.start] } else { Vec::new() });
        }
        let known = pattern!(r"FREQ=(?:DAILY|WEEKLY|MONTHLY|YEARLY)\b", NO_FLAGS);
        let by_time = pattern!(r"BY(?:HOUR|MINUTE|SECOND)=", NO_FLAGS);
        if known.search(&rule)?.is_none() || by_time.search(&rule)?.is_some() {
            return Err(Error::Value);
        }
        let ends = pattern!(r"UNTIL=(\w+)", NO_FLAGS);
        let mut written = String::with_capacity(rule.len());
        let mut kept = 0;
        for found in ends.finditer(&rule)? {
            let (Some((_, end)), Some((from, _))) = (found.byte_span(0), found.byte_span(1)) else { continue };
            let until = self.end_of_series(found.group(1).unwrap_or_default())?;
            written.push_str(rule.get(kept..from).unwrap_or_default());
            written.push_str(&until.strftime("%Y%m%dT%H%M%S").to_string());
            kept = end;
        }
        written.push_str(rule.get(kept..).unwrap_or_default());
        let gone = self.out.iter().map(|one| Ok(self.own(&one.zone, &one.value)?.0)).collect::<Result<HashSet<_>>>()?;
        let mut found = between(rrulestr(&written, self.start, false)?, after, before)?;
        found.retain(|at| !gone.contains(at));
        Ok(found)
    }

    /// When it begins, for all of it that touches the time from `first` to `last`; a day more on both sides, for the zones.
    pub fn starts(&self, first: PyDateTime, last: PyDateTime) -> Result<Vec<PyDateTime>> {
        self.begins(first.civil(), last.civil())?.into_iter().map(stamped).collect()
    }

    fn told(&self) -> Result<Told> {
        if matches!(text::upper(self.text("CLASS")).as_str(), "PRIVATE" | "CONFIDENTIAL") {
            return Ok(Told { title: PRIVATE.to_owned(), place: None });
        }
        let place = Some(plain(self.text("LOCATION"), PLACE_CHARS)?).filter(|place| !place.is_empty());
        let title = plain(self.text("SUMMARY"), TITLE_CHARS)?;
        Ok(Told { title: if title.is_empty() { UNTITLED.to_owned() } else { title }, place })
    }
}

fn zone_of(zones: &HashMap<String, Zone>, name: &str, value: &str) -> Result<Zone> {
    if text::strip(value).ends_with('Z') {
        return Ok(Zone::Utc);
    }
    if let Some(zone) = zones.get(name) {
        return Ok(zone.clone());
    }
    // A name nobody has explained is taken for this zone.
    match Zone::named(name) {
        Some(zone) => Ok(zone),
        None => Zone::here(),
    }
}

/// What a published calendar holds.
pub struct Calendar {
    pub entries: Vec<Entry>,
    /// How many entries could not be read.
    pub unread: usize,
    /// Something was refused for a date that `dateutil` might have guessed at.
    pub guessed: bool,
}

pub fn read(written: &str) -> Result<Calendar> {
    let folded = pattern!(r"\r?\n[ \t]", NO_FLAGS);
    let events = pattern!(r"BEGIN:VEVENT\r?\n(.*?)END:VEVENT", Flags::DOTALL);
    let written = folded.sub("", written)?;
    let (zones, guessed) = brought(&written)?;
    let zones = Rc::new(zones);
    let mut calendar = Calendar { entries: Vec::new(), unread: 0, guessed };
    for block in events.finditer(&written)? {
        match Entry::read(block.group(1).unwrap_or_default(), Rc::clone(&zones)) {
            Ok(entry) => calendar.entries.push(entry),
            Err(Error::Key | Error::Value | Error::Overflow) => calendar.unread = calendar.unread.saturating_add(1),
            Err(Error::Guessed) => (calendar.unread, calendar.guessed) = (calendar.unread.saturating_add(1), true),
            Err(wrong) => return Err(wrong),
        }
    }
    Ok(calendar)
}

/// What a published calendar says of some days, and what of it could not be read.
pub struct Looked {
    pub told: Days,
    pub unread_entries: usize,
    pub unread_series: usize,
    pub guessed: bool,
}

pub fn look(written: &str, days: &[Date], now: PyDateTime) -> Result<Looked> {
    let (first, last) = edges(days)?;
    let (first, last) = (first.civil(), last.civil());
    let mut calendar = read(written)?;
    let mut instead = HashSet::new();
    for entry in &calendar.entries {
        instead.extend(entry.stands_for()?);
    }
    let mut spans = Vec::new();
    let mut unread_series = 0_usize;
    for entry in &calendar.entries {
        let off = pattern!(r"\s*(?:cancell?ed|취소됨|취소)\s*:", Flags::IGNORECASE);
        if text::upper(entry.text("STATUS")) == "CANCELLED" || off.match_(entry.text("SUMMARY"))?.is_some() {
            continue;
        }
        let starts = match entry.begins(first, last) {
            Ok(starts) => starts,
            Err(wrong @ (Error::Value | Error::Overflow | Error::Guessed)) => {
                calendar.guessed |= wrong == Error::Guessed;
                unread_series = unread_series.saturating_add(1);
                continue;
            }
            Err(wrong) => return Err(wrong),
        };
        for at in starts {
            let begins = entry.here(at, false)?;
            if entry.stands_for()?.is_none() && instead.contains(&(entry.text("UID"), begins)) {
                continue;
            }
            let ends = entry.here(add(at, entry.lasts)?, false)?;
            spans.push(Span {
                begins: stamped(begins)?,
                ends: stamped(ends)?,
                whole: entry.whole,
                told: entry.told()?,
                key: String::new(),
            });
        }
    }
    Ok(Looked { told: on_days(&spans, days, now, false)?, unread_entries: calendar.unread, unread_series, guessed: calendar.guessed })
}
