//! Pure booking time parsing, recurrence, and formatting from `backend/booked.py`.

use crate::py::date::{Date, DateError, DateTime};
use crate::py::re::{Flags, Re};
use crate::py::{num, text};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::fmt;
use std::sync::LazyLock;

pub const LATE_S: f64 = 1800.0;
pub const MIN_EVERY: i64 = 10;
pub const MOST: i64 = 30;
pub const TICK_S: f64 = 5.0;
pub const SAME_S: f64 = 180.0;
pub const PASSED_M: i64 = 180;

pub const GARBLED: &str = "예약 시각이 틀리게 적혀서 예약하지 못했다. 언제 할지 다시 묻는다";
pub const NO_TIME: &str = "몇 시에 할지 보스의 말에 없다. 몇 시인지 묻는다";
pub const PAST: &str = "그 시각은 이미 지났다. 언제로 할지 묻는다";

const WEEKDAYS: [char; 7] = ['월', '화', '수', '목', '금', '토', '일'];
const MAX_MINUTES: i64 = 366 * 1440;

const LOOK_DAYS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookedError {
    Garbled,
    NoTime,
    Past,
    Value(&'static str),
    Type(&'static str),
    Overflow(&'static str),
    ZeroDivision,
    Index,
    Os,
}

impl BookedError {
    pub fn message(&self) -> &'static str {
        match self {
            BookedError::Garbled => GARBLED,
            BookedError::NoTime => NO_TIME,
            BookedError::Past => PAST,
            BookedError::Value(msg) | BookedError::Type(msg) | BookedError::Overflow(msg) => msg,
            BookedError::ZeroDivision => "division by zero",
            BookedError::Index => "index out of range",
            BookedError::Os => "local time unavailable",
        }
    }

    pub fn py_exception(&self) -> &'static str {
        match self {
            BookedError::Garbled | BookedError::NoTime | BookedError::Past | BookedError::Value(_) => "ValueError",
            BookedError::Type(_) => "TypeError",
            BookedError::Overflow(_) => "OverflowError",
            BookedError::ZeroDivision => "ZeroDivisionError",
            BookedError::Index => "IndexError",
            BookedError::Os => "OSError",
        }
    }
}

impl fmt::Display for BookedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for BookedError {}

impl From<DateError> for BookedError {
    fn from(error: DateError) -> Self {
        match error {
            DateError::Value => Self::Value("invalid date or time"),
            DateError::Overflow => Self::Overflow("date or time overflow"),
            DateError::Os => Self::Os,
        }
    }
}

static CLOCK_RE: LazyLock<Result<Re, String>> = LazyLock::new(|| Re::new(r"(\d{1,2}):(\d{2})", Flags::EMPTY).map_err(|e| e.to_string()));
static MONTHDAY_RE: LazyLock<Result<Re, String>> = LazyLock::new(|| Re::new(r"(\d{1,2})일", Flags::EMPTY).map_err(|e| e.to_string()));

fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                num::float_str(f)
            } else {
                n.to_string()
            }
        }
        other => other.to_string(),
    }
}

pub fn _minutes(value: &Value) -> Result<Option<i64>, BookedError> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::Number(n) => {
            let Some(v) = n.as_i64() else {
                return Err(BookedError::Garbled);
            };
            if v > 0 && v <= MAX_MINUTES { Ok(Some(v)) } else { Err(BookedError::Garbled) }
        }
        _ => Err(BookedError::Garbled),
    }
}

pub fn _clock(value: &Value) -> Result<Option<i64>, BookedError> {
    match value {
        Value::Null => return Ok(None),
        Value::String(s) if s.is_empty() => return Ok(None),
        _ => {}
    }
    let s = py_str(value);
    let Ok(re) = CLOCK_RE.as_ref() else {
        return Err(BookedError::Garbled);
    };
    let Ok(Some(m)) = re.fullmatch(&s) else {
        return Err(BookedError::Garbled);
    };
    let Some(hh) = m.group(1).and_then(|g| num::int_of(g).ok()) else {
        return Err(BookedError::Garbled);
    };
    let Some(mm) = m.group(2).and_then(|g| num::int_of(g).ok()) else {
        return Err(BookedError::Garbled);
    };
    let minutes = hh.saturating_mul(60).saturating_add(mm);
    if minutes > 1440 || mm > 59 {
        return Err(BookedError::Garbled);
    }
    i64::try_from(minutes).map(Some).map_err(|_| BookedError::Garbled)
}

pub fn _date(value: &Value) -> Result<Option<Date>, BookedError> {
    match value {
        Value::Null => return Ok(None),
        Value::String(s) if s.is_empty() => return Ok(None),
        _ => {}
    }
    let s = py_str(value);
    Date::fromisoformat(&s).map(Some).map_err(|_| BookedError::Garbled)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnceSpec {
    pub once: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorSpec {
    pub anchor: f64,
    pub every: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<bool>,
}

fn deserialize_required_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarSpec {
    pub date: String,
    pub end: String,
    pub days: Vec<i64>,
    pub monthdays: Vec<i64>,
    pub time: i64,
    #[serde(deserialize_with = "deserialize_required_option")]
    pub until: Option<i64>,
    pub every: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Spec {
    Once(OnceSpec),
    Anchor(AnchorSpec),
    Calendar(CalendarSpec),
}

pub fn alike(one: &Spec, other: &Spec) -> bool {
    match (one, other) {
        (Spec::Anchor(a), Spec::Anchor(b)) => {
            if !a.first.unwrap_or(false) && !b.first.unwrap_or(false) {
                return a.every == b.every;
            }
            a.first == b.first && a.every == b.every && (a.anchor - b.anchor).abs() < SAME_S
        }
        (Spec::Once(a), Spec::Once(b)) => (a.once - b.once).abs() < SAME_S,
        (Spec::Calendar(a), Spec::Calendar(b)) => a == b,
        _ => false,
    }
}

pub fn _day(day: Date, today: Date) -> String {
    match day.days_since(today) {
        0 => "오늘".to_owned(),
        1 => "내일".to_owned(),
        2 => "모레".to_owned(),
        _ => {
            if day.year() != today.year() {
                format!("{}년 {}월 {}일", day.year(), day.month(), day.day())
            } else {
                format!("{}월 {}일", day.month(), day.day())
            }
        }
    }
}

pub fn _hour(minutes: i64) -> String {
    if minutes == 1440 {
        return "밤 12시".to_owned();
    }
    let hour = minutes.div_euclid(60);
    let minute = minutes.rem_euclid(60);
    let base = crate::phrases::hour_ko(hour);
    if minute != 0 { format!("{base} {minute}분") } else { base }
}

pub fn _span(minutes: i64) -> String {
    let hours = minutes.div_euclid(60);
    let rest = minutes.rem_euclid(60);
    match (hours != 0, rest != 0) {
        (true, true) => format!("{hours}시간 {rest}분"),
        (true, false) => format!("{hours}시간"),
        (false, true) => format!("{rest}분"),
        (false, false) => String::new(),
    }
}

pub fn _days(value: &Value) -> Result<(Vec<i64>, Vec<i64>), BookedError> {
    let mut weekdays: BTreeSet<i64> = BTreeSet::new();
    let mut monthdays: BTreeSet<i64> = BTreeSet::new();
    let items: Vec<String> = match value {
        Value::String(s) => vec![s.clone()],
        Value::Null | Value::Bool(false) => Vec::new(),
        Value::Number(n) if n.as_i64() == Some(0) || n.as_u64() == Some(0) || n.as_f64() == Some(0.0) => Vec::new(),
        Value::Array(arr) => arr.iter().map(py_str).collect(),
        Value::Object(map) => map.keys().cloned().collect(),
        _ => return Err(BookedError::Type("not iterable")),
    };
    let Ok(re) = MONTHDAY_RE.as_ref() else {
        return Err(BookedError::Garbled);
    };
    for name in items {
        let word = text::strip(&name);
        match word {
            "매일" => weekdays.extend(0..7),
            "평일" => weekdays.extend(0..5),
            "주말" => weekdays.extend([5, 6]),
            _ => {
                let day = word.strip_suffix("요일").unwrap_or(word);
                if day.chars().count() == 1
                    && let Some(ch) = day.chars().next()
                    && let Some(idx) = WEEKDAYS.iter().position(|&w| w == ch)
                {
                    weekdays.insert(i64::try_from(idx).unwrap_or(i64::MAX));
                    continue;
                }
                if let Ok(Some(m)) = re.fullmatch(word)
                    && let Some(d) = m.group(1).and_then(|g| num::int_of(g).ok())
                    && (1..=31).contains(&d)
                    && let Ok(d64) = i64::try_from(d)
                {
                    monthdays.insert(d64);
                    continue;
                }
                return Err(BookedError::Garbled);
            }
        }
    }
    Ok((weekdays.into_iter().collect(), monthdays.into_iter().collect()))
}

fn next_step(start: f64, after: f64, step: i64) -> Result<f64, BookedError> {
    if after < start {
        return Ok(start);
    }
    if step == 0 {
        return Err(BookedError::ZeroDivision);
    }
    let q = ((after - start) / (step as f64)).floor();
    if q.is_nan() {
        return Err(BookedError::Value("cannot convert float NaN to integer"));
    }
    if !q.is_finite() {
        return Err(BookedError::Overflow("cannot convert float infinity to integer"));
    }
    Ok(start + (q + 1.0) * (step as f64))
}

pub fn next_after(spec: &Spec, after: f64) -> Result<Option<f64>, BookedError> {
    match spec {
        Spec::Once(o) => Ok(if o.once > after { Some(o.once) } else { None }),
        Spec::Anchor(a) => {
            let step = a.every.saturating_mul(60);
            next_step(a.anchor, after, step).map(Some)
        }
        Spec::Calendar(c) => {
            let step = c.every.saturating_mul(60);
            let first = if c.date.is_empty() { Date::MIN } else { Date::fromisoformat(&c.date)? };
            let last = if c.end.is_empty() { Date::MAX } else { Date::fromisoformat(&c.end)? };
            let after_day = DateTime::from_timestamp(after)?.date().add_days(-1)?;
            let mut day = after_day.max(first);
            let until = c.until.unwrap_or(1439);
            let wrap = if until < c.time { 1440 } else { 0 };
            let span = until.saturating_sub(c.time).saturating_add(wrap).saturating_mul(60);
            let limit = if step != 0 { span as f64 } else { 0.0 };
            let has_filter = !c.days.is_empty() || !c.monthdays.is_empty();
            for _ in 0..LOOK_DAYS {
                if day > last {
                    break;
                }
                if !has_filter || c.days.contains(&day.weekday()) || c.monthdays.contains(&i64::from(day.day())) {
                    let start = DateTime::midnight(day).add_minutes(c.time)?.timestamp()?;
                    let due = if step == 0 || after < start { start } else { next_step(start, after, step)? };
                    if due > after && due - start <= limit {
                        return Ok(Some(due));
                    }
                }
                day = day.add_days(1)?;
            }
            Ok(None)
        }
    }
}

pub fn moment(at: f64, now: DateTime) -> Result<String, BookedError> {
    let ahead = at - now.timestamp()?;
    if ahead > 0.0 && ahead < 3600.0 {
        let mins = num::round(ahead / 60.0).map_err(|_| BookedError::Value("round failed"))?.max(1);
        return Ok(format!("{mins}분 뒤"));
    }
    let then = DateTime::from_timestamp(at)?;
    if then.hour() == 0 && then.minute() == 0 {
        let prev = then.date().add_days(-1)?;
        return Ok(format!("{} 밤 12시", _day(prev, now.date())));
    }
    let mins = i64::from(then.hour()).saturating_mul(60).saturating_add(i64::from(then.minute()));
    Ok(format!("{} {}", _day(then.date(), now.date()), _hour(mins)))
}

fn weekday_char(day: i64) -> Result<char, BookedError> {
    let idx = if day < 0 { 7i64.checked_add(day) } else { Some(day) };
    let Some(u) = idx.and_then(|v| usize::try_from(v).ok()) else {
        return Err(BookedError::Index);
    };
    WEEKDAYS.get(u).copied().ok_or(BookedError::Index)
}

pub fn said(spec: &Spec, now: DateTime) -> Result<String, BookedError> {
    match spec {
        Spec::Once(o) => Ok(format!("{}에", moment(o.once, now)?)),
        Spec::Anchor(a) => {
            let begins = if a.first.unwrap_or(false) && a.anchor > now.timestamp()? {
                format!("{}부터 ", moment(a.anchor, now)?)
            } else {
                String::new()
            };
            Ok(format!("{begins}{}마다", _span(a.every)))
        }
        Spec::Calendar(c) => {
            let mut words: Vec<String> = Vec::new();
            if !c.days.is_empty() || !c.monthdays.is_empty() {
                let first = if c.date.is_empty() { None } else { Some(Date::fromisoformat(&c.date)?) };
                let last = if c.end.is_empty() { None } else { Some(Date::fromisoformat(&c.end)?) };
                if let Some(f) = first
                    && f > now.date()
                {
                    words.push(format!("{}부터", _day(f, now.date())));
                }
                if let Some(l) = last {
                    words.push(format!("{}까지", _day(l, now.date())));
                }
                if !c.monthdays.is_empty() {
                    let parts: Vec<String> = c.monthdays.iter().map(|d| format!("{d}일")).collect();
                    words.push(format!("매달 {}", parts.join(", ")));
                }
                if !c.days.is_empty() {
                    let group = if c.days.as_slice() == [0, 1, 2, 3, 4, 5, 6] {
                        Some("매일")
                    } else if c.days.as_slice() == [0, 1, 2, 3, 4] {
                        Some("평일")
                    } else if c.days.as_slice() == [5, 6] {
                        Some("주말")
                    } else {
                        None
                    };
                    match group {
                        Some("매일") => words.push("매일".to_owned()),
                        Some(g) => words.push(format!("{g}마다")),
                        None => {
                            let mut parts = Vec::with_capacity(c.days.len());
                            for &d in &c.days {
                                parts.push(format!("{}요일", weekday_char(d)?));
                            }
                            words.push(format!("매주 {}", parts.join(", ")));
                        }
                    }
                }
            } else {
                let first = Date::fromisoformat(&c.date)?;
                let last = Date::fromisoformat(&c.end)?;
                if first == last {
                    words.push(_day(first, now.date()));
                } else {
                    words.push(format!("{}부터 {}까지 매일", _day(first, now.date()), _day(last, now.date())));
                }
            }
            if c.every == 0 {
                words.push(format!("{}에", _hour(c.time)));
            } else {
                if c.time != 0 || c.until.is_some() {
                    let mut span_s = format!("{}부터", _hour(c.time));
                    if let Some(u) = c.until {
                        span_s.push(' ');
                        span_s.push_str(&_hour(u));
                        span_s.push_str("까지");
                    }
                    words.push(span_s);
                }
                words.push(format!("{}마다", _span(c.every)));
            }
            Ok(words.join(" "))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum When {
    Map(Map<String, Value>),
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

pub fn read(raw: &When, now: DateTime) -> Result<Spec, BookedError> {
    let When::Map(map) = raw else {
        return Err(BookedError::NoTime);
    };
    let get = |k: &str| map.get(k).unwrap_or(&Value::Null);
    let later = _minutes(get("in"))?;
    let every = _minutes(get("every"))?;
    let mut clock = _clock(get("time"))?;
    let until = _clock(get("until"))?;
    let mut first = _date(get("date"))?;
    let last = _date(get("end"))?;
    let (weekdays, monthdays) = _days(get("days"))?;
    let repeats = !weekdays.is_empty() || !monthdays.is_empty();

    if let Some(ev) = every
        && clock.is_none()
        && let Some(u) = until
        && (later.is_some() || !(repeats || first.is_some() || last.is_some()))
    {
        let start = now.add_minutes(later.unwrap_or(ev))?;
        let c = i64::from(start.hour()).saturating_mul(60).saturating_add(i64::from(start.minute()));
        let diff = c.saturating_sub(u);
        if diff > 0 && diff < PASSED_M {
            return Err(BookedError::Past);
        }
        clock = Some(c);
    }

    if !repeats && first.is_none() && last.is_none() && clock.is_none() && until.is_none() {
        let Some(wait) = later.or(every) else {
            return Err(BookedError::NoTime);
        };
        let start = now.timestamp()? + (wait.saturating_mul(60) as f64);
        let Some(ev) = every else {
            return Ok(Spec::Once(OnceSpec { once: start }));
        };
        let is_first = later.is_some_and(|l| l != ev);
        return Ok(Spec::Anchor(AnchorSpec { anchor: start, every: ev, first: is_first.then_some(true) }));
    }

    if clock.is_none() && every.is_none() {
        return Err(BookedError::NoTime);
    }

    let mut cal = CalendarSpec {
        date: first.map(Date::isoformat).unwrap_or_default(),
        end: last.map(Date::isoformat).unwrap_or_default(),
        days: weekdays,
        monthdays,
        time: clock.unwrap_or(0),
        until,
        every: every.unwrap_or(0),
    };

    if !repeats {
        if first.is_none()
            && last.is_none()
            && every.is_none()
            && let Some(c) = clock
        {
            if now.offset().is_some() {
                return Err(BookedError::Type("can't compare offset-naive and offset-aware datetimes"));
            }
            let start = DateTime::midnight(now.date()).add_minutes(c)?;
            let chosen = if start.civil() > now.civil() { start } else { start.add_days(1)? };
            return Ok(Spec::Once(OnceSpec { once: chosen.timestamp()? }));
        }
        if first.is_none() {
            let today = now.date().isoformat();
            let mut probe = cal.clone();
            probe.date = today.clone();
            probe.end = last.map(Date::isoformat).unwrap_or(today);
            let f = if matches!(next_after(&Spec::Calendar(probe), now.timestamp()?)?, Some(ts) if ts != 0.0) {
                now.date()
            } else {
                now.date().add_days(1)?
            };
            first = Some(f);
            cal.date = f.isoformat();
        }
        if let Some(end_date) = last.or(first) {
            cal.end = end_date.isoformat();
        }
    }

    let spec = Spec::Calendar(cal);
    if next_after(&spec, now.timestamp()?)?.is_none() {
        return Err(BookedError::Past);
    }
    Ok(spec)
}

fn is_empty_value(v: &Value) -> bool {
    matches!(v, Value::Null) || matches!(v, Value::String(s) if s.is_empty())
}

pub fn moved(spec: &Spec, old: &Map<String, Value>, new: &When, now: DateTime) -> Result<(When, Spec), BookedError> {
    let mut said_map: Map<String, Value> = Map::new();
    if let When::Map(obj) = new {
        for (k, v) in obj {
            if !is_empty_value(v) {
                said_map.insert(k.clone(), v.clone());
            }
        }
    }
    let only_hours = !said_map.is_empty() && said_map.keys().all(|k| matches!(k.as_str(), "time" | "until" | "every"));
    if !only_hours {
        return Ok((new.clone(), read(new, now)?));
    }

    if let Spec::Anchor(a) = spec
        && !said_map.contains_key("until")
    {
        let ev_in = said_map.get("every").unwrap_or(&Value::Null);
        let every = _minutes(ev_in)?.unwrap_or(a.every);
        let now_ts = now.timestamp()?;
        let anew = now_ts + (every.saturating_mul(60) as f64);
        let anchor = if let Some(t) = said_map.get("time") {
            let mut one = Map::new();
            one.insert("time".to_owned(), t.clone());
            match read(&When::Map(one), now)? {
                Spec::Once(o) => o.once,
                _ => return Err(BookedError::Value("unexpected spec")),
            }
        } else if a.first.unwrap_or(false) && a.anchor > now_ts {
            a.anchor
        } else {
            anew
        };
        let out_spec = Spec::Anchor(AnchorSpec { anchor, every, first: (anchor != anew).then_some(true) });
        let mut out_when = Map::new();
        out_when.insert("every".to_owned(), json!(every));
        return Ok((When::Map(out_when), out_spec));
    }

    let mut kept: Map<String, Value> = Map::new();
    for (k, v) in old {
        if k != "in" && !is_empty_value(v) {
            kept.insert(k.clone(), v.clone());
        }
    }
    match spec {
        Spec::Anchor(a) => {
            let ts = match next_after(spec, now.timestamp()?)? {
                Some(t) if t != 0.0 => t,
                _ => a.anchor,
            };
            let start = DateTime::from_timestamp(ts)?;
            kept.insert("time".to_owned(), Value::String(start.strftime("%H:%M")?));
        }
        Spec::Calendar(c) => {
            kept.insert("time".to_owned(), Value::String(format!("{:02}:{:02}", c.time.div_euclid(60), c.time.rem_euclid(60))));
        }
        Spec::Once(_) => {}
    }
    for (k, v) in said_map {
        kept.insert(k, v);
    }
    let when = When::Map(kept);
    let out_spec = read(&when, now)?;
    Ok((when, out_spec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_messages_match_python() -> Result<(), BookedError> {
        let now = DateTime::fromisoformat("2026-12-27T14:00:00")?;
        assert_eq!(read(&When::Text("내일".to_owned()), now), Err(BookedError::NoTime));
        assert_eq!(BookedError::NoTime.message(), NO_TIME);
        assert_eq!(_minutes(&json!(0)), Err(BookedError::Garbled));
        assert_eq!(BookedError::Garbled.message(), GARBLED);
        let mut past = Map::new();
        past.insert("date".to_owned(), json!("2026-12-26"));
        past.insert("time".to_owned(), json!("09:00"));
        assert_eq!(read(&When::Map(past), now), Err(BookedError::Past));
        assert_eq!(BookedError::Past.message(), PAST);
        Ok(())
    }

    #[test]
    fn moment_uses_half_even_rounding() -> Result<(), BookedError> {
        let now = DateTime::fromisoformat("2026-12-27T14:00:00+09:00")?;
        let base = now.timestamp()?;
        assert_eq!(moment(base + 150.0, now).as_deref(), Ok("2분 뒤"));
        assert_eq!(moment(base + 210.0, now).as_deref(), Ok("4분 뒤"));
        Ok(())
    }
}
