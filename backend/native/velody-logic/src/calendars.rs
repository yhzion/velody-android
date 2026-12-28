//! Both of his calendars from `backend/calendars.py`: the times the agent writes, how an entry is told, Google's entries
//! in the names of the company's, and the marks by which the agent names one. The connectors stay out.

use crate::company_calendar::{self as company, PRIVATE, TITLE_CHARS, UNTITLED, plain, spoken};
use crate::py::date::{Date, DateTime};
use crate::py::re::{Flags, Re, ReError};
use crate::py::{text, value};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;

pub const ZONE: &str = "Asia/Seoul";
/// An entry longer than this is nobody's meeting.
const LONGEST_DAYS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// What the agent is told.
    Refused(String),
    Python(company::Error),
}

impl<E: Into<company::Error>> From<E> for Fault {
    fn from(wrong: E) -> Self {
        Self::Python(wrong.into())
    }
}

type Result<T, E = Fault> = std::result::Result<T, E>;

fn refused<T>(words: String) -> Result<T> {
    Err(Fault::Refused(words))
}

/// Python's `str(value or "")`.
fn or_empty(of: Option<&Value>) -> String {
    of.filter(|of| value::truthy(of)).map(value::str).unwrap_or_default()
}

fn read_time(written: &str) -> Result<DateTime, company::Error> {
    Ok(DateTime::fromisoformat(&written.replace('Z', "+00:00"))?)
}

/// A time of an entry as the agent has written it, as it is on this clock, to the minute.
pub fn when(given: Option<&Value>, what: &str) -> Result<DateTime> {
    static AT: LazyLock<std::result::Result<Re, ReError>> =
        LazyLock::new(|| Re::new(r"\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2})?(?:\.\d{1,7})?(?:Z|[+-]\d{2}:?\d{2})?)?", Flags::EMPTY));
    let written = or_empty(given);
    let written = text::strip(&written);
    if AT.as_ref().map_err(Clone::clone)?.fullmatch(written)?.is_none() {
        return refused(if written.is_empty() {
            format!("{what}: 시각이 적혀 있지 않다")
        } else {
            format!("{what}: 2026-12-25T15:00 꼴의 시각으로 적는다. {}는 시각이 아니다", text::slice_chars(written, None, Some(40)))
        });
    }
    let Ok(at) = read_time(&written.replace(' ', "T")) else { return refused(format!("{what}: 시각을 읽을 수 없다")) };
    let at = company::here(at)?;
    Ok(DateTime::naive(at.civil().date().at(at.hour(), at.minute(), 0, 0))?)
}

/// The start and the end of an entry as the agent has written them, and whether it is for a whole day.
pub fn span(given: &Map<String, Value>, what: &str, whole: Option<bool>) -> Result<(DateTime, DateTime, bool)> {
    let (start, end) = (given.get("start"), given.get("end"));
    let (mut begins, mut ends) = (when(start, &format!("{what}의 시작"))?, when(end, &format!("{what}의 끝"))?);
    // Not said: two bare dates are a whole day, and nothing else is.
    let whole = whole.unwrap_or_else(|| [start, end].iter().all(|at| !text::upper(&or_empty(*at)).contains('T')));
    if whole {
        (begins, ends) = (DateTime::midnight(begins.date()), DateTime::midnight(ends.date()));
        if ends.date() <= begins.date() {
            return refused(format!("{what}: 하루 종일인 일정의 시작과 끝은 날짜의 0시이고, 끝은 마지막 날의 다음 날이다"));
        }
    }
    let length = ends.civil().duration_since(begins.civil());
    if !length.is_positive() {
        return refused(format!("{what}: 끝이 시작보다 뒤여야 한다"));
    }
    if length.as_secs() > LONGEST_DAYS * 86_400 {
        return refused(format!("{what}: {LONGEST_DAYS}일가까운 일정은 하나가 아니다. 나눠서 적는다"));
    }
    Ok((begins, ends, whole))
}

/// When an entry is, as it is said here: 12월 25일(금) 오후 3시부터 오후 4시까지.
pub fn told_at(begins: DateTime, ends: DateTime, whole: bool) -> Result<String> {
    let said = |at: DateTime| format!("{}월 {}일({})", at.date().month(), at.date().day(), company::weekday_name(at.date()));
    let midnight = |at: DateTime| at.civil().time() == jiff::civil::Time::MIN;
    let mut out = said(begins);
    if whole {
        if ends.civil().duration_since(begins.civil()).as_secs() >= 2 * 86_400 {
            let last: Date = ends.add_days(-1)?.date();
            out.push_str(&format!("부터 {:02}월 {:02}일까지", last.month(), last.day()));
        }
        out.push_str(" 하루 종일");
        return Ok(out);
    }
    out = format!("{out} {}", spoken(begins));
    if begins.date() != ends.date() {
        out.push_str(&format!("부터 {} {}까지", said(ends), spoken(ends)));
    } else if !midnight(ends) {
        out.push_str(&format!("부터 {}까지", spoken(ends)));
    }
    Ok(out)
}

pub fn stamp(at: DateTime) -> String {
    let at = at.civil();
    format!("{:04}-{:02}-{:02}T{:02}:{:02}", at.year(), at.month(), at.day(), at.hour(), at.minute())
}

/// A time as Google takes it.
pub fn go(at: DateTime) -> String {
    format!("{}:{:02}", stamp(at), at.second())
}

/// A time as the company's account takes it.
pub fn ms(at: DateTime) -> Value {
    json!({"dateTime": go(at), "timeZone": ZONE})
}

/// Python's `"date" in one` for what is no object: a text or list that holds it, and what cannot be asked.
fn has_date(one: &Value) -> Result<bool> {
    match one {
        Value::Object(fields) => Ok(fields.contains_key("date")),
        Value::Array(items) => Ok(items.iter().any(|item| item == "date")),
        Value::String(written) => Ok(written.contains("date")),
        Value::Null | Value::Bool(_) | Value::Number(_) => Err(company::Error::Type.into()),
    }
}

/// Google's `start` or `end` with the time as it is on this clock; empty for one that cannot be read.
fn google_time(one: Option<&Value>) -> Result<Value> {
    let written = match one.filter(|one| value::truthy(one)) {
        None => String::new(),
        Some(Value::Object(fields)) => match fields.get("date") {
            // A whole day, from one midnight to the next.
            Some(date) => {
                let at = format!("{}T00:00:00.0000000", value::str(date));
                return Ok(json!({"dateTime": at, "timeZone": ZONE, "ianaTimeZone": ZONE}));
            }
            None => fields.get("dateTime").map(value::str).unwrap_or_default(),
        },
        Some(other) => {
            return Err(if has_date(other)? { company::Error::Type } else { company::Error::Attribute }.into());
        }
    };
    let here = match read_time(&written).and_then(company::here) {
        Ok(here) => here,
        Err(company::Error::Value) => return Ok(json!({})),
        Err(wrong) => return Err(wrong.into()),
    };
    let at = go(here);
    Ok(json!({"dateTime": at, "timeZone": ZONE, "ianaTimeZone": ZONE}))
}

fn object(of: &Value) -> Result<&Map<String, Value>> {
    of.as_object().ok_or(Fault::Python(company::Error::Attribute))
}

/// Who else comes.
fn others(attendees: Option<&Value>) -> Result<Vec<Value>> {
    let mut others = Vec::new();
    match attendees.filter(|of| value::truthy(of)) {
        None => {}
        Some(Value::Array(items)) => {
            for one in items {
                if !object(one)?.get("self").is_some_and(value::truthy) {
                    others.push(one.clone());
                }
            }
        }
        // Python goes through a text or an object and asks its letters or keys for `get`.
        Some(Value::String(_) | Value::Object(_)) => return Err(company::Error::Attribute.into()),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(company::Error::Type.into()),
    }
    Ok(others)
}

/// One entry of Google as its account gives it, in the names of the company's.
pub fn own(event: &Map<String, Value>) -> Result<Value> {
    let said = |key: &str| or_empty(event.get(key));
    let (start, end) = (google_time(event.get("start"))?, google_time(event.get("end"))?);
    let all_day = match event.get("start").filter(|of| value::truthy(of)) {
        Some(start) => has_date(start)?,
        None => false,
    };
    let organizer = match event.get("organizer").filter(|of| value::truthy(of)) {
        Some(organizer) => object(organizer)?.get("self").is_some_and(value::truthy),
        None => false,
    };
    let is = |key: &str, word: &str| event.get(key).is_some_and(|of| of == word);
    Ok(json!({
        "id": said("id"), "subject": said("summary"), "start": start, "end": end, "location": said("location"),
        "isAllDay": all_day, "isCancelled": is("status", "cancelled"),
        "private": is("visibility", "private") || is("visibility", "confidential"), "isOrganizer": organizer,
        "attendees": others(event.get("attendees"))?, "recurring": event.get("recurringEventId").is_some_and(value::truthy),
    }))
}

/// What may be said of an entry: of one that is not for everybody, only that it is not.
pub fn told(event: &Map<String, Value>) -> Result<String> {
    if event.get("private") != Some(&Value::Bool(false)) {
        return Ok(PRIVATE.to_owned());
    }
    let title = plain(&or_empty(event.get("subject")), TITLE_CHARS)?;
    Ok(if title.is_empty() { UNTITLED.to_owned() } else { title })
}

/// When an entry as it was read begins or ends, as it is on this clock; `None` when it cannot be read.
pub fn at_of(event: &Map<String, Value>, key: &str) -> Result<Option<DateTime>> {
    let written = match event.get(key).filter(|of| value::truthy(of)) {
        None => String::new(),
        Some(Value::Object(fields)) => fields.get("dateTime").map(value::str).unwrap_or_default(),
        Some(_) => return Ok(None),
    };
    match read_time(&written) {
        Ok(at) => Ok(Some(company::here(at)?)),
        Err(_unreadable) => Ok(None),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calendar {
    Company,
    Google,
}

/// What a mark names: the account, and the entry as it stood when the job read it.
#[derive(Debug)]
pub struct Named {
    pub account: Calendar,
    pub id: String,
    pub event: Map<String, Value>,
}

/// The marks of the process that reads for the job (`c1`, `g2`), in its memory and nowhere else.
#[derive(Debug, Default)]
pub struct Marks {
    named: HashMap<String, Named>,
    company: u64,
    google: u64,
}

impl Marks {
    /// The short name the agent uses for this entry.
    pub fn mark(&mut self, account: Calendar, id: String, event: Map<String, Value>) -> String {
        let (letter, last) = match account {
            Calendar::Company => ('c', &mut self.company),
            Calendar::Google => ('g', &mut self.google),
        };
        *last = last.saturating_add(1);
        let mark = format!("{letter}{last}");
        self.named.insert(mark.clone(), Named { account, id, event });
        mark
    }

    /// What a mark stands for; `Refused` when it names one that was never given.
    pub fn entry(&self, mark: Option<&Value>) -> Result<&Named> {
        match self.named.get(text::strip(&or_empty(mark))) {
            Some(named) if !named.id.is_empty() => Ok(named),
            _ => refused("그 번호의 일정이 없다. calendar_events로 먼저 찾는다".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Calendar, Marks};
    use serde_json::{Map, json};

    // No case can hold the table between two calls, so the numbering is checked here.
    #[test]
    fn a_mark_is_counted_per_calendar_and_names_only_what_has_a_key() {
        let mut marks = Marks::default();
        assert_eq!(marks.mark(Calendar::Company, "E1".to_owned(), Map::new()), "c1");
        assert_eq!(marks.mark(Calendar::Google, "E2".to_owned(), Map::new()), "g1");
        assert_eq!(marks.mark(Calendar::Company, String::new(), Map::new()), "c2");
        assert_eq!(marks.entry(Some(&json!(" g1 "))).map(|named| (named.account, named.id.as_str())), Ok((Calendar::Google, "E2")));
        for unknown in [json!("c2"), json!("c3"), json!(0)] {
            assert!(marks.entry(Some(&unknown)).is_err(), "{unknown}");
        }
    }
}
