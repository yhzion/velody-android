//! The views of days: the days a spoken period means, what of the account's entries may be told, and one day as facts
//! for screen and voice.

use super::zones::Zone;
use super::{Error, NO_FLAGS, Result, pattern, stamped};
use crate::agent_acts::line;
use crate::phrases::hour_ko;
use crate::py::date::{Date, DateTime};
use crate::py::re::Flags;
use crate::py::{text, value};
use crate::weather::day_offsets;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::num::NonZeroUsize;

pub const PRIVATE: &str = "비공개 일정";
pub const UNTITLED: &str = "제목 없는 일정";
pub const WHOLE_DAY: &str = "하루 종일";
pub const TITLE_CHARS: NonZeroUsize = match NonZeroUsize::new(80) {
    Some(chars) => chars,
    None => NonZeroUsize::MIN,
};
pub const PLACE_CHARS: NonZeroUsize = match NonZeroUsize::new(60) {
    Some(chars) => chars,
    None => NonZeroUsize::MIN,
};
const WEEKDAY_NAMES: [&str; 7] = ["월", "화", "수", "목", "금", "토", "일"];

/// What may be told of an entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Told {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

/// One entry at one time, as it is on this clock.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Span {
    pub begins: DateTime,
    pub ends: DateTime,
    pub whole: bool,
    pub told: Told,
    /// By which the agent may name this entry again to have it changed: none for one of the published calendar.
    #[serde(default)]
    pub key: String,
}

#[derive(Debug, Serialize)]
pub struct Shown {
    #[serde(flatten)]
    pub told: Told,
    pub time: String,
    pub clock: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Day {
    pub day: String,
    pub date: Date,
    pub weekday: String,
    pub events: Vec<Shown>,
}

#[derive(Debug, Serialize)]
pub struct Days {
    pub days: Vec<Day>,
}

/// The weekday of a date as it is said here.
pub(crate) fn weekday_name(date: Date) -> &'static str {
    usize::try_from(date.weekday()).ok().and_then(|n| WEEKDAY_NAMES.get(n)).copied().unwrap_or_default()
}

/// The days a spoken period refers to; today when it is none.
pub fn days_of(when: Option<&str>, today: Date) -> Result<Vec<Date>> {
    let said = when.unwrap_or("").replace(' ', "");
    if let Ok(day) = Date::fromisoformat(&said) {
        return Ok(vec![day]);
    }
    if said == "이번주" || said == "다음주" {
        let monday = today.add_days(today.weekday().saturating_neg())?.add_days(if said == "다음주" { 7 } else { 0 })?;
        let mut days = Vec::new();
        for n in 0..7 {
            let day = monday.add_days(n)?;
            if day >= today {
                days.push(day);
            }
        }
        return Ok(days);
    }
    day_offsets(when, today).into_iter().map(|n| Ok(today.add_days(n)?)).collect()
}

/// When the first of these days begins and the last one ends.
pub fn edges(days: &[Date]) -> Result<(DateTime, DateTime)> {
    let (first, last) = days.first().zip(days.last()).ok_or(Error::Index)?;
    Ok((DateTime::midnight(*first), DateTime::midnight(last.add_days(1)?)))
}

/// A title or place as it may be said: one line, without links, addresses and what escapes them.
pub fn plain(written: &str, limit: NonZeroUsize) -> Result<String> {
    let escaped = pattern!(r"\\(.)", NO_FLAGS);
    let link = pattern!(r"<?(?:https?://|www\.|mailto:|tel:)\S+|\S+@\S+", NO_FLAGS);
    let written = escaped.sub_with(written, |found, _| {
        let after = found.group(1).unwrap_or_default();
        Ok(if after == "n" || after == "N" { " " } else { after }.to_owned())
    })?;
    Ok(text::strip_of(&line(&link.sub(" ", &written)?, limit.get()), " ;,|·-").to_owned())
}

pub fn spoken(at: DateTime) -> String {
    let hour = hour_ko(i64::from(at.hour()));
    if at.minute() == 0 { hour } else { format!("{hour} {}분", at.minute()) }
}

/// A time of the connector as it is on this clock.
fn connector_time(at: &Value) -> Result<DateTime> {
    let written = written_time(at)?;
    let at = at.as_object().ok_or(Error::Type)?;
    let zone = match at.get("ianaTimeZone").filter(|zone| value::truthy(zone)) {
        Some(zone) => zone,
        None => at.get("timeZone").ok_or(Error::Key)?,
    };
    let name = zone.as_str().ok_or(Error::Type)?;
    let Some(zone) = Zone::named(name) else {
        // `ZoneInfo` takes a name that is no plain relative path for a wrong value, any other for a zone it has not.
        let plain = !name.is_empty() && name.split('/').all(|part| !matches!(part, "" | "." | ".."));
        return Err(if plain { Error::ZoneNotFound } else { Error::Value });
    };
    stamped(zone.convert(written.civil(), false, &Zone::here()?)?.0)
}

fn written_time(at: &Value) -> Result<DateTime> {
    let at = at.as_object().ok_or(Error::Type)?;
    Ok(DateTime::fromisoformat(at.get("dateTime").ok_or(Error::Key)?.as_str().ok_or(Error::Type)?)?)
}

/// `company_calendar._here`: a whole day is that day wherever one is.
pub fn when_of(at: &Value, whole: bool) -> Result<DateTime> {
    if whole { written_time(at) } else { connector_time(at) }
}

/// Python's `value or ""` where a text is expected.
fn said<'a>(event: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match event.get(key) {
        Some(found) if value::truthy(found) => found.as_str().ok_or(Error::Type),
        _ => Ok(""),
    }
}

/// The entries of the account (`company.events`): title, place, time; of one that is not for everybody only the time.
pub fn spans_of(events: &[Map<String, Value>]) -> Result<Vec<Span>> {
    let off = pattern!(r"\s*(?:cancell?ed|취소됨|취소)\s*:", Flags::IGNORECASE);
    let mut spans = Vec::new();
    for event in events {
        let title = said(event, "subject")?;
        if off.match_(title)?.is_some() {
            continue;
        }
        let whole = event.get("isAllDay") == Some(&Value::Bool(true));
        let time = |key: &str| when_of(event.get(key).ok_or(Error::Key)?, whole);
        let (begins, ends) = match time("start").and_then(|begins| Ok((begins, time("end")?))) {
            Ok(times) => times,
            Err(Error::Key | Error::Value | Error::Type | Error::Os | Error::ZoneNotFound) => continue,
            Err(wrong) => return Err(wrong),
        };
        let told = if event.get("private") == Some(&Value::Bool(false)) {
            let place = Some(plain(said(event, "location")?, PLACE_CHARS)?).filter(|place| !place.is_empty());
            let title = plain(title, TITLE_CHARS)?;
            Told { title: if title.is_empty() { UNTITLED.to_owned() } else { title }, place }
        } else {
            Told { title: PRIVATE.to_owned(), place: None }
        };
        let key = event.get("id").filter(|id| value::truthy(id)).map(value::str).unwrap_or_default();
        spans.push(Span { begins, ends, whole, told, key });
    }
    Ok(spans)
}

/// Two times in Python's order; one with an offset and one without cannot be ordered.
fn order(one: DateTime, two: DateTime, mixed: &mut bool) -> Ordering {
    let instant =
        |at: DateTime| at.offset().map(|offset| at.civil().duration_since(jiff::civil::DateTime::ZERO).saturating_sub(offset.duration()));
    match (instant(one), instant(two)) {
        (None, None) => one.civil().cmp(&two.civil()),
        (Some(one), Some(two)) => one.cmp(&two),
        (Some(_), None) | (None, Some(_)) => {
            *mixed = true;
            Ordering::Equal
        }
    }
}

fn in_order(spans: &[Span]) -> Result<Vec<&Span>> {
    let mut sorted: Vec<&Span> = spans.iter().collect();
    let mut mixed = false;
    sorted.sort_by(|one, two| {
        two.whole
            .cmp(&one.whole)
            .then_with(|| order(one.begins, two.begins, &mut mixed))
            .then_with(|| order(one.ends, two.ends, &mut mixed))
    });
    if mixed { Err(Error::Type) } else { Ok(sorted) }
}

/// What stands on these days, as one set of facts for screen and voice; `keys`: and by which mark the agent may name
/// each one again.
pub fn on_days(spans: &[Span], days: &[Date], now: DateTime, keys: bool) -> Result<Days> {
    let mut found = Vec::new();
    let mut sorted = None;
    for &day in days {
        let opens = DateTime::midnight(day);
        let closes = opens.add_days(1)?;
        let away = day.days_since(now.date());
        let sorted = match &sorted {
            Some(sorted) => sorted,
            None => sorted.insert(in_order(spans)?),
        };
        let mut events = Vec::new();
        for span in sorted {
            let (begins, ends) = (span.begins, span.ends);
            if begins.offset().is_some() {
                return Err(Error::Type);
            }
            if begins.civil() >= closes.civil() {
                continue;
            }
            if ends.offset().is_some() {
                return Err(Error::Type);
            }
            if !(ends.civil() > opens.civil() || begins.civil() == ends.civil() && opens.civil() <= begins.civil()) {
                continue;
            }
            let from = if opens.civil() > begins.civil() { opens } else { begins };
            let to = if closes.civil() < ends.civil() { closes } else { ends };
            let clock = |at: DateTime| format!("{:02}:{:02}", at.hour(), at.minute());
            let whole = span.whole || (from.civil(), to.civil()) == (opens.civil(), closes.civil());
            let (time, shown) = if whole {
                (WHOLE_DAY.to_owned(), WHOLE_DAY.to_owned())
            } else if from.civil() == to.civil() {
                (spoken(from), clock(from))
            } else if to.civil() == closes.civil() {
                (format!("{}부터 자정까지", spoken(from)), format!("{}–24:00", clock(from)))
            } else {
                (format!("{}부터 {}까지", spoken(from), spoken(to)), format!("{}–{}", clock(from), clock(to)))
            };
            let state = (away == 0 && !whole).then(|| {
                if to.civil() <= now.civil() {
                    "지났다"
                } else if from.civil() <= now.civil() {
                    "하는 중"
                } else {
                    "아직 안 했다"
                }
            });
            let id = Some(span.key.clone()).filter(|key| keys && !key.is_empty());
            events.push(Shown { told: span.told.clone(), time, clock: shown, state, id });
        }
        let name = match away {
            0 => Cow::Borrowed("오늘"),
            1 => Cow::Borrowed("내일"),
            2 => Cow::Borrowed("모레"),
            _ => Cow::Owned(format!("{}월 {}일", day.month(), day.day())),
        };
        found.push(Day { day: name.into_owned(), date: day, weekday: format!("{}요일", weekday_name(day)), events });
    }
    Ok(Days { days: found })
}

/// The entries of the account on these days for the agent; with `words`, those that show one of them; `keys`: and the
/// key each is named by. Days without any are left out.
pub fn entries(events: &[Map<String, Value>], first: Date, last: Date, words: &str, keys: bool, now: DateTime) -> Result<Days> {
    let spans = spans_of(events)?;
    let days = (0..=last.days_since(first)).map(|n| Ok(first.add_days(n)?)).collect::<Result<Vec<_>>>()?;
    let mut told = on_days(&spans, &days, now, keys)?;
    let words = text::lower(words);
    let asked = text::split(&words);
    for day in &mut told.days {
        day.events.retain(|event| {
            let shown = text::lower(&format!("{} {}", event.told.title, event.told.place.as_deref().unwrap_or_default()));
            asked.is_empty() || asked.iter().any(|word| shown.contains(word))
        });
    }
    told.days.retain(|day| !day.events.is_empty());
    Ok(told)
}

/// The copy of the account's entries: when it was read, from which day on, and what stands there.
#[derive(Debug, Serialize, Deserialize)]
pub struct Near(pub f64, pub Date, pub Vec<Span>);

/// What the reader of the account remembers between two questions.
#[derive(Debug, Default)]
pub struct Diary {
    pub near: Option<Near>,
}

impl Diary {
    /// An entry has been put in, moved or taken out: the copy of the account is read again when he next asks.
    pub fn forget(&mut self) {
        self.near = None;
    }

    /// How many seconds old the copy is; `clock` shows seconds that only run forwards. A copy that began before
    /// yesterday is as good as none.
    pub fn age(&self, clock: f64, today: Date) -> Result<f64> {
        match &self.near {
            Some(Near(at, from, _)) if *from >= today.add_days(-1)? => Ok(clock - at),
            _ => Ok(f64::INFINITY),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Diary, Near};
    use crate::py::date::Date;

    // The judge's diary has no clock it can write down, so the age of a copy that counts is checked here.
    #[test]
    fn a_copy_counts_from_yesterday_on() {
        let day = |n| Date::new(2027, 1, n).unwrap_or(Date::MIN);
        let mut diary = Diary { near: Some(Near(4900.0, day(12), Vec::new())) };
        assert_eq!(diary.age(5000.0, day(13)), Ok(100.0));
        assert_eq!(diary.age(5000.0, day(14)), Ok(f64::INFINITY));
        diary.forget();
        assert_eq!(diary.age(5000.0, day(13)), Ok(f64::INFINITY));
    }
}
