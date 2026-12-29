//! Python 3.14 civil dates, datetimes and fixed UTC offsets.

use jiff::civil::{Date as CivilDate, DateTime as CivilDateTime, ISOWeekDate, Time, Weekday};
use jiff::fmt::strtime;
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateError {
    Value,
    Overflow,
    Os,
}

impl DateError {
    pub const fn py_exception(self) -> &'static str {
        match self {
            Self::Value => "ValueError",
            Self::Overflow => "OverflowError",
            Self::Os => "OSError",
        }
    }
}

impl fmt::Display for DateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.py_exception())
    }
}

impl std::error::Error for DateError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date(CivilDate);

impl Date {
    pub const MIN: Self = Self(CivilDate::constant(1, 1, 1));
    pub const MAX: Self = Self(CivilDate::MAX);

    pub fn new(year: i16, month: i8, day: i8) -> Result<Self, DateError> {
        Self::checked(CivilDate::new(year, month, day).map_err(|_| DateError::Value)?, DateError::Value)
    }

    fn checked(date: CivilDate, error: DateError) -> Result<Self, DateError> {
        (date.year() >= 1).then_some(Self(date)).ok_or(error)
    }

    pub fn fromisoformat(s: &str) -> Result<Self, DateError> {
        let bytes = s.as_bytes();
        let bytes = match (bytes.len(), bytes.get(4)) {
            (10, Some(b'W' | b'0'..=b'9')) => bytes.get(..8).ok_or(DateError::Value)?,
            _ => bytes,
        };
        parse_date(bytes).ok_or(DateError::Value)
    }

    pub fn isoformat(self) -> String {
        self.0.to_string()
    }

    pub fn year(self) -> i16 {
        self.0.year()
    }

    pub fn month(self) -> i8 {
        self.0.month()
    }

    pub fn day(self) -> i8 {
        self.0.day()
    }

    pub fn weekday(self) -> i64 {
        i64::from(self.0.weekday().to_monday_zero_offset())
    }

    pub fn add_days(self, days: i64) -> Result<Self, DateError> {
        Ok(DateTime::midnight(self).add_days(days)?.date())
    }

    pub fn days_since(self, other: Self) -> i64 {
        self.0.duration_since(other.0).as_secs() / 86_400
    }

    pub fn strftime(self, format: &str) -> Result<String, DateError> {
        DateTime::midnight(self).strftime(format)
    }
}

fn digits(s: &[u8]) -> Option<i32> {
    s.iter().try_fold(0, |n, &b| b.is_ascii_digit().then(|| n * 10 + i32::from(b - b'0')))
}

fn parse_date(s: &[u8]) -> Option<Date> {
    let year = i16::try_from(digits(s.get(..4)?)?).ok()?;
    if year == 0 {
        return None;
    }
    match s.get(4..)? {
        [b'W', w, x, rest @ ..] | [b'-', b'W', w, x, rest @ ..] => {
            let week = i8::try_from(digits(&[*w, *x])?).ok()?;
            let weekday = match (s.get(4), rest) {
                (_, []) => Weekday::Monday,
                (Some(b'W'), [d]) | (Some(b'-'), [b'-', d]) => Weekday::from_monday_one_offset(i8::try_from(digits(&[*d])?).ok()?).ok()?,
                _ => return None,
            };
            Date::checked(ISOWeekDate::new(year, week, weekday).ok()?.date(), DateError::Value).ok()
        }
        [m, n, d, e] | [b'-', m, n, b'-', d, e] => {
            Date::new(year, i8::try_from(digits(&[*m, *n])?).ok()?, i8::try_from(digits(&[*d, *e])?).ok()?).ok()
        }
        _ => None,
    }
}

fn datetime_date_len(s: &[u8]) -> usize {
    match (s.get(4), s.get(5)) {
        (Some(b'-'), Some(b'W')) => match s.get(8..) {
            Some([b'-', _, rest @ ..]) if !rest.first().is_some_and(u8::is_ascii_digit) => 10,
            _ => 8,
        },
        (Some(b'W'), _) => match s.get(7..) {
            Some(rest) => {
                let run = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                if run == 1 || (run > 0 && run % 2 == 0) { 8 } else { 7 }
            }
            None => 7,
        },
        (Some(b'-'), _) => 10,
        _ => 8,
    }
}

#[derive(Debug, Clone, Copy)]
struct Clock {
    hour: i8,
    minute: i8,
    second: i8,
    microsecond: i32,
}

fn clock(s: &[u8], followed_by_zone: bool) -> Option<Clock> {
    let field = |part| i8::try_from(digits(part)?).ok();
    let end = |rest: &[u8]| rest.is_empty() || rest == b"\0" || (followed_by_zone && rest.len() == 1);
    let (hour, rest) = s.split_at_checked(2)?;
    let extended = rest.starts_with(b":");
    let (minute, second, microsecond) = if end(rest) {
        (0, 0, 0)
    } else {
        let (minute, rest) = rest.get(usize::from(extended)..)?.split_at_checked(2)?;
        if end(rest) {
            (field(minute)?, 0, 0)
        } else {
            let rest = if extended { rest.strip_prefix(b":")? } else { rest };
            let (second, rest) = rest.split_at_checked(2)?;
            let micros = if end(rest) {
                0
            } else {
                let fraction = match rest {
                    [b'.' | b',', fraction @ ..] if !fraction.is_empty() => fraction,
                    _ if !extended && rest.len() >= 2 => rest,
                    _ => return None,
                };
                let run = fraction.iter().take_while(|b| b.is_ascii_digit()).count();
                let (whole, tail) = fraction.split_at_checked(run)?;
                if run == 0 || !(tail.is_empty() || (run >= 6 && (followed_by_zone || tail.starts_with(b"\0")))) {
                    return None;
                }
                let mut n = 0;
                for i in 0..6 {
                    n = n * 10 + whole.get(i).map_or(0, |b| i32::from(b - b'0'));
                }
                n
            };
            (field(minute)?, field(second)?, micros)
        }
    };
    Some(Clock { hour: field(hour)?, minute, second, microsecond })
}

/// A Python fixed offset, including its subsecond precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offset(i64);

impl Offset {
    pub const UTC: Self = Self(0);

    pub fn from_microseconds(micros: i64) -> Result<Self, DateError> {
        (-86_400_000_000 < micros && micros < 86_400_000_000).then_some(Self(micros)).ok_or(DateError::Value)
    }

    pub fn from_seconds(seconds: i32) -> Result<Self, DateError> {
        Self::from_microseconds(i64::from(seconds) * 1_000_000)
    }

    pub fn duration(self) -> SignedDuration {
        SignedDuration::from_micros(self.0)
    }

    fn isoformat(self) -> String {
        let sign = if self.0 < 0 { '-' } else { '+' };
        let total = self.0.abs();
        let seconds = total / 1_000_000;
        let (h, m, s, u) = (seconds / 3600, seconds / 60 % 60, seconds % 60, total % 1_000_000);
        let mut result = format!("{sign}{h:02}:{m:02}");
        if s != 0 || u != 0 {
            result.push_str(&format!(":{s:02}"));
        }
        if u != 0 {
            result.push_str(&format!(".{u:06}"));
        }
        result
    }
}

const EPOCH: CivilDateTime = CivilDate::constant(1970, 1, 1).to_datetime(Time::MIN);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    civil: CivilDateTime,
    offset: Option<Offset>,
    fold: bool,
}

impl DateTime {
    pub const fn midnight(date: Date) -> Self {
        Self { civil: date.0.to_datetime(Time::MIN), offset: None, fold: false }
    }

    /// A time without a zone; Python's years begin at 1.
    pub fn naive(civil: CivilDateTime) -> Result<Self, DateError> {
        Date::checked(civil.date(), DateError::Overflow)?;
        Ok(Self { civil, offset: None, fold: false })
    }

    pub fn fromisoformat(text: &str) -> Result<Self, DateError> {
        let (date, rest) = text.split_at_checked(datetime_date_len(text.as_bytes())).ok_or(DateError::Value)?;
        let mut date = parse_date(date.as_bytes()).ok_or(DateError::Value)?;
        if rest.is_empty() {
            return Ok(Self::midnight(date));
        }
        let time = rest.get(rest.chars().next().ok_or(DateError::Value)?.len_utf8()..).ok_or(DateError::Value)?.as_bytes();
        let zone_start = time.iter().position(|b| matches!(b, b'+' | b'-' | b'Z'));
        let (time, zone) = time.split_at_checked(zone_start.unwrap_or(time.len())).ok_or(DateError::Value)?;
        let parts = clock(time, zone_start.is_some()).ok_or(DateError::Value)?;
        let time = if parts.hour == 24 && parts.minute == 0 && parts.second == 0 && parts.microsecond == 0 {
            date = date.add_days(1).map_err(|_| DateError::Value)?;
            Time::MIN
        } else {
            Time::new(parts.hour, parts.minute, parts.second, parts.microsecond * 1000).map_err(|_| DateError::Value)?
        };
        let offset = match zone {
            [] => None,
            [b'Z'] | [b'Z', 0, ..] => Some(Offset::UTC),
            [sign @ (b'+' | b'-'), rest @ ..] => {
                let parts = clock(rest, false).ok_or(DateError::Value)?;
                let seconds = i64::from(parts.hour) * 3600 + i64::from(parts.minute) * 60 + i64::from(parts.second);
                let micros = if seconds == 0 { 0 } else { seconds * 1_000_000 + i64::from(parts.microsecond) };
                Some(Offset::from_microseconds(if *sign == b'-' { -micros } else { micros })?)
            }
            _ => return Err(DateError::Value),
        };
        Ok(Self { civil: date.0.to_datetime(time), offset, fold: false })
    }

    pub fn isoformat(self) -> String {
        let mut result = format!("{:.6}", self.civil);
        if self.microsecond() == 0 {
            result.truncate(19);
        }
        if let Some(offset) = self.offset {
            result.push_str(&offset.isoformat());
        }
        result
    }

    pub fn date(self) -> Date {
        Date(self.civil.date())
    }
    pub fn hour(self) -> i8 {
        self.civil.hour()
    }
    pub fn minute(self) -> i8 {
        self.civil.minute()
    }
    pub fn second(self) -> i8 {
        self.civil.second()
    }
    pub fn microsecond(self) -> i32 {
        self.civil.subsec_nanosecond() / 1000
    }
    pub fn offset(self) -> Option<Offset> {
        self.offset
    }
    pub fn fold(self) -> bool {
        self.fold
    }
    pub fn with_fold(self, fold: bool) -> Self {
        Self { fold, ..self }
    }
    pub fn weekday(self) -> i64 {
        self.date().weekday()
    }

    pub fn civil(self) -> CivilDateTime {
        self.civil
    }

    fn checked_add(self, seconds: i64) -> Result<Self, DateError> {
        let duration = self.civil.duration_since(EPOCH).checked_add(SignedDuration::from_secs(seconds)).ok_or(DateError::Overflow)?;
        let civil = EPOCH.checked_add(duration).map_err(|_| DateError::Overflow)?;
        Date::checked(civil.date(), DateError::Overflow)?;
        Ok(Self { civil, fold: false, ..self })
    }

    /// The same wall time, as it stands in `zone`: `replace(tzinfo=zone)`.
    pub fn in_zone(self, zone: &TimeZone) -> Result<Self, DateError> {
        let offset = zone.to_ambiguous_timestamp(self.civil).offset();
        let offset = match offset {
            AmbiguousOffset::Unambiguous { offset } => offset,
            AmbiguousOffset::Gap { before, after } | AmbiguousOffset::Fold { before, after } => {
                if self.fold {
                    after
                } else {
                    before
                }
            }
        };
        Ok(Self { offset: Some(Offset::from_seconds(offset.seconds())?), ..self })
    }

    /// `astimezone(zone)`: the same moment on the clocks of `zone`. What has no offset is of this computer's zone.
    pub fn astimezone(self, zone: &TimeZone) -> Result<Self, DateError> {
        let offset = match self.offset {
            Some(offset) => offset,
            None => self.in_zone(&system_zone()?)?.offset.ok_or(DateError::Os)?,
        };
        let utc = self.civil.checked_sub(offset.duration()).map_err(|_| DateError::Overflow)?;
        let there = zone.to_offset(zone_timestamp(utc.duration_since(EPOCH)));
        let there = Offset::from_seconds(there.seconds())?;
        let civil = utc.checked_add(there.duration()).map_err(|_| DateError::Overflow)?;
        Date::checked(civil.date(), DateError::Overflow)?;
        Ok(Self { civil, offset: Some(there), fold: false })
    }

    pub fn add_days(self, days: i64) -> Result<Self, DateError> {
        self.checked_add(days.checked_mul(86_400).ok_or(DateError::Overflow)?)
    }

    pub fn add_minutes(self, minutes: i64) -> Result<Self, DateError> {
        self.checked_add(minutes.checked_mul(60).ok_or(DateError::Overflow)?)
    }

    pub fn from_timestamp(at: f64) -> Result<Self, DateError> {
        Self::from_timestamp_in(at, &system_zone()?)
    }

    pub fn from_timestamp_in(at: f64, zone: &TimeZone) -> Result<Self, DateError> {
        let (civil, offset) = local_civil(at, zone)?;
        // CPython probes one day earlier to recover fold, even on the minimum date.
        if civil.date() == Date::MIN.0 {
            return Err(DateError::Value);
        }
        let fold = matches!(zone.to_ambiguous_timestamp(civil).offset(), AmbiguousOffset::Fold { after, .. } if offset == after);
        Ok(Self { civil, offset: None, fold })
    }

    pub fn from_timestamp_offset(at: f64, offset: Offset) -> Result<Self, DateError> {
        let utc = EPOCH.checked_add(timestamp_duration(at)?).map_err(|_| DateError::Value)?;
        Date::checked(utc.date(), DateError::Value)?;
        let civil = utc.checked_add(offset.duration()).map_err(|_| DateError::Overflow)?;
        Date::checked(civil.date(), DateError::Overflow)?;
        Ok(Self { civil, offset: Some(offset), fold: false })
    }

    pub fn timestamp(self) -> Result<f64, DateError> {
        if let Some(offset) = self.offset { Ok(self.timestamp_at_offset(offset)) } else { self.timestamp_in(&system_zone()?) }
    }

    fn timestamp_at_offset(self, offset: Offset) -> f64 {
        let micros = self.civil.duration_since(EPOCH).as_micros() - offset.duration().as_micros();
        // Correct for widening the integer to f64 before the division.
        let numerator = micros as f64;
        let seconds = numerator / 1_000_000.0;
        let remainder = (-seconds).mul_add(1_000_000.0, numerator) + (micros - numerator as i128) as f64;
        seconds + remainder / 1_000_000.0
    }

    pub fn timestamp_in(self, zone: &TimeZone) -> Result<f64, DateError> {
        if let Some(offset) = self.offset {
            return Ok(self.timestamp_at_offset(offset));
        }
        let local_seconds = self.civil.duration_since(EPOCH).as_micros().div_euclid(1_000_000) as i64;
        let at_edge = self.date().days_since(Date::MIN) < 2 || Date::MAX.days_since(self.date()) < 2;
        if at_edge {
            // CPython first interprets the wall time as UTC, then probes for another offset.
            local_civil(local_seconds as f64, zone)?;
        }
        let offset = match zone.to_ambiguous_timestamp(self.civil).offset() {
            AmbiguousOffset::Unambiguous { offset } => offset,
            AmbiguousOffset::Gap { before, after } | AmbiguousOffset::Fold { before, after } => {
                if self.fold {
                    after
                } else {
                    before
                }
            }
        };
        let seconds = local_seconds - i64::from(offset.seconds());
        if at_edge {
            local_civil((seconds + if self.fold { 86_400 } else { -86_400 }) as f64, zone)?;
        }
        Ok(seconds as f64 + f64::from(self.microsecond()) / 1_000_000.0)
    }

    pub fn strftime(self, format: &str) -> Result<String, DateError> {
        self.format_with_zone(format, None)
    }

    fn format_with_zone(self, format: &str, abbreviation: Option<&str>) -> Result<String, DateError> {
        let mut spec = String::with_capacity(format.len());
        let mut chars = format.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                spec.push(c);
                continue;
            }
            match chars.next() {
                Some('Y') if abbreviation.is_some() => spec.push_str("%-Y"),
                Some('f') => spec.push_str("%6f"),
                Some('Z') => {
                    if let Some(name) = abbreviation {
                        spec.push_str(&name.replace('%', "%%"));
                    } else if let Some(offset) = self.offset {
                        spec.push_str("UTC");
                        if offset != Offset::UTC {
                            spec.push_str(&offset.isoformat());
                        }
                    }
                }
                Some('z') => {
                    if let Some(offset) = self.offset {
                        spec.push_str(&offset.isoformat().replace(':', ""));
                    }
                }
                Some(code) => {
                    spec.push('%');
                    spec.push(code);
                }
                None => spec.push_str("%%"),
            }
        }
        strtime::format(&spec, self.civil).map_err(|_| DateError::Value)
    }
}

fn local_civil(at: f64, zone: &TimeZone) -> Result<(CivilDateTime, jiff::tz::Offset), DateError> {
    let at = timestamp_duration(at)?;
    let offset = zone.to_offset(zone_timestamp(at));
    let duration = at.checked_add(SignedDuration::from_secs(i64::from(offset.seconds()))).ok_or(DateError::Overflow)?;
    let civil = EPOCH.checked_add(duration).map_err(|_| DateError::Value)?;
    Date::checked(civil.date(), DateError::Value)?;
    Ok((civil, offset))
}

pub fn strftime_local(format: &str, at: f64, zone: &TimeZone) -> Result<String, DateError> {
    let at = at.floor();
    let instant = zone_timestamp(timestamp_duration(at)?);
    let info = zone.to_offset_info(instant);
    let (civil, offset) = local_civil(at, zone)?;
    let civil = DateTime { civil, offset: Some(Offset::from_seconds(offset.seconds())?), fold: false };
    civil.format_with_zone(format, Some(info.abbreviation()))
}

fn system_zone() -> Result<TimeZone, DateError> {
    TimeZone::try_system().map_err(|_| DateError::Os)
}

fn timestamp_duration(at: f64) -> Result<SignedDuration, DateError> {
    if at.is_nan() {
        return Err(DateError::Value);
    }
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&at) {
        return Err(DateError::Overflow);
    }
    // Check the range of a platform tm_year before converting to Jiff's civil range.
    if at.abs() > 67_768_036_200_000_000.0 {
        return Err(DateError::Os);
    }
    if at.abs() > 400_000_000_000.0 {
        return Err(DateError::Value);
    }
    let whole = at.trunc();
    let micros = ((at - whole) * 1_000_000.0).round_ties_even() as i64;
    Ok(SignedDuration::from_micros((whole as i64) * 1_000_000 + micros))
}

fn zone_timestamp(duration: SignedDuration) -> Timestamp {
    Timestamp::from_duration(duration).unwrap_or_else(|_| if duration.is_negative() { Timestamp::MIN } else { Timestamp::MAX })
}

macro_rules! iso_serde {
    ($ty:ty) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.isoformat())
            }
        }
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Self::fromisoformat(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
            }
        }
    };
}

iso_serde!(Date);
iso_serde!(DateTime);

pub fn strftime_system(format: &str, at: f64) -> Result<String, DateError> {
    strftime_local(format, at, &system_zone()?)
}
