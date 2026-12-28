use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::num::NonZeroUsize;
use velody_logic::company_calendar::{self as cc, Diary, Entry, Error, Near, Property, Span};
use velody_logic::py::date::{Date, DateTime};
use velody_logic::py::{num, text, value as py_value};

/// `_Entry` as the cases write it.
#[derive(Deserialize)]
struct Written {
    #[serde(default)]
    zones: Map<String, Value>,
    #[serde(default)]
    fields: HashMap<String, (HashMap<String, String>, String)>,
    #[serde(default)]
    out: Vec<(HashMap<String, String>, String)>,
    #[serde(default)]
    whole: bool,
    #[serde(default)]
    start: Option<DateTime>,
    #[serde(default)]
    lasts: f64,
}

fn property((mut about, value): (HashMap<String, String>, String)) -> Property {
    let zone = about.remove("TZID").unwrap_or_default();
    Property { zone: zone.trim_matches('"').to_owned(), value }
}

/// The entry of a case. It has no zone of its own, which every `Entry` has: with a time that would need one, Python
/// only falls over.
fn entry(args: &Args, needs_zone: bool) -> Result<Entry, NotAsked> {
    let written: Written = args.read(0, "self", None)?;
    let zoned = |(name, (_, value)): (&String, &(HashMap<String, String>, String))| name == "RRULE" && value.contains(['Z', 'z']);
    if !written.zones.is_empty() || needs_zone || !written.out.is_empty() || written.fields.iter().any(zoned) {
        return Err(NotAsked("an entry without the zone that this needs".to_owned()));
    }
    let start = match written.start {
        Some(start) => start,
        None => DateTime::midnight(Date::MIN),
    };
    let lasts = num::round(written.lasts).ok().and_then(|lasts| i64::try_from(lasts).ok());
    let lasts = lasts.ok_or_else(|| NotAsked("lasts is no span of time".to_owned()))?;
    let fields = written.fields.into_iter().map(|(name, field)| (name, property(field))).collect();
    let out = written.out.into_iter().map(property).collect();
    Entry::made(fields, out, written.whole, start, lasts).map_err(|wrong| NotAsked(wrong.to_string()))
}

fn raised(wrong: Error) -> Asked {
    if wrong == Error::Guessed {
        return Err(NotAsked("a date that iCalendar does not write: dateutil guesses at it".to_owned()));
    }
    Ok(Answer::Raises(wrong.py_name()))
}

fn said<T: serde::Serialize>(done: Result<T, Error>) -> Asked {
    done.map_or_else(raised, got)
}

fn read<T: DeserializeOwned>(args: &Args, place: usize, name: &str) -> Result<T, NotAsked> {
    args.read(place, name, None)
}

fn flag(args: &Args, place: usize, name: &str) -> bool {
    args.arg(place, name, None).is_some_and(py_value::truthy)
}

fn now(args: &Args) -> Result<DateTime, NotAsked> {
    DateTime::fromisoformat(&args.now).map_err(|wrong| NotAsked(format!("now: {wrong}")))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "days_of" => {
            let when = match args.arg(0, "when", None) {
                Some(Value::String(when)) => Some(when.as_str()),
                Some(other) if py_value::truthy(other) => return Err(NotAsked("when is no text".to_owned())),
                _ => None,
            };
            said(cc::days_of(when, read(args, 1, "today")?))
        }
        "edges" => said(cc::edges(&read::<Vec<Date>>(args, 0, "days")?)),
        "_plain" => {
            let limit = usize::try_from(args.integer(1, "limit", None)?).ok().and_then(NonZeroUsize::new);
            let limit = limit.ok_or_else(|| NotAsked("a title has room for one character at least".to_owned()))?;
            said(cc::plain(&args.text(0, "text")?, limit))
        }
        "_spoken" => got(cc::spoken(read(args, 0, "at")?)),
        "_here" => {
            let at = args.json_keys()?.arg(0, "at", None).ok_or_else(|| NotAsked("missing argument at".to_owned()))?;
            match cc::when_of(at, flag(args, 1, "whole")) {
                Err(wrong @ Error::ZoneNotFound) => Ok(Answer::Says(wrong.py_name(), unknown_zone(at))),
                done => said(done),
            }
        }
        "_spans_of" => said(cc::spans_of(&read::<Vec<Map<String, Value>>>(args.json_keys()?, 0, "events")?)),
        "entries" => {
            let events: Vec<Map<String, Value>> = read(args.json_keys()?, 0, "events")?;
            let words = args.read::<String>(3, "words", Some(String::new()))?;
            let (first, last) = (read(args, 1, "first")?, read(args, 2, "last")?);
            said(cc::entries(&events, first, last, &words, flag(args, 4, "keys"), now(args)?))
        }
        "on_days" => {
            let spans: Vec<Map<String, Value>> = read(args, 0, "spans")?;
            let spans = spans.into_iter().map(|span| serde_json::from_value(Value::Object(span)));
            let spans: Vec<Span> = spans.collect::<Result<_, _>>().map_err(|wrong| NotAsked(format!("spans: {wrong}")))?;
            let days: Vec<Date> = read(args, 1, "days")?;
            said(cc::on_days(&spans, &days, read(args, 2, "now")?, flag(args, 3, "keys")))
        }
        "look" => match cc::look(&args.text(0, "text")?, &read::<Vec<Date>>(args, 1, "days")?, read(args, 2, "now")?) {
            Ok(looked) if looked.guessed => raised(Error::Guessed),
            done => said(done.map(|looked| looked.told)),
        },
        "_read" => match cc::read(&args.text(0, "text")?) {
            Ok(calendar) if calendar.guessed => raised(Error::Guessed),
            Ok(calendar) if calendar.entries.is_empty() => got(Vec::<Value>::new()),
            Ok(_) => Err(NotAsked("the entries hold time zones of Python".to_owned())),
            Err(wrong) => raised(wrong),
        },
        "Diary.forget" => {
            let mut diary = diary(args)?.0;
            diary.forget();
            Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), json!({"_near": value(diary.near)?}))])))
        }
        "Diary._age" => {
            let (diary, clock) = diary(args)?;
            match diary.age(clock.unwrap_or_default(), read(args, 1, "today")?) {
                Ok(age) if age.is_infinite() => got(json!({"$float": "inf"})),
                Ok(_) if clock.is_none() => Err(NotAsked("a diary without a clock".to_owned())),
                done => said(done),
            }
        }
        "_Entry._until" => {
            let value = args.text(1, "value")?;
            let needs_zone = value.chars().count() != 8 && value.ends_with('Z');
            said(entry(args, needs_zone)?.until(&value))
        }
        "_Entry.starts" => said(entry(args, false)?.starts(read(args, 1, "first")?, read(args, 2, "last")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}

/// What `str` says of a `ZoneInfoNotFoundError`, which the judge compares word for word.
fn unknown_zone(at: &Value) -> String {
    let zone = ["ianaTimeZone", "timeZone"].into_iter().filter_map(|key| at.get(key)).find(|zone| py_value::truthy(zone));
    text::repr_str(&format!("No time zone found with key {}", zone.and_then(Value::as_str).unwrap_or_default()))
}

/// The diary of a case and what its clock shows: the judge holds `time.monotonic` at 5000.
fn diary(args: &Args) -> Result<(Diary, Option<f64>), NotAsked> {
    #[derive(Deserialize)]
    struct Case {
        _near: Option<Near>,
        _clock: Option<String>,
    }
    let case: Case = read(args, 0, "self")?;
    Ok((Diary { near: case._near }, case._clock.map(|_monotonic| 5000.0)))
}
