//! Lookup rules, independent of service I/O.

use crate::py::date::{Date, DateError, DateTime, Offset};
use crate::py::{
    num,
    re::{Flags, Re, ReError},
    text, value,
};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::BTreeSet, sync::LazyLock};

mod expr;
mod money;
mod sources;
mod web;
pub use expr::{Quantity, calculate, grounded, grouped};
pub use money::{Amounts, Dimensions, Rates, adds_up, amounts, amounts_in, coin, count, rate};
pub use sources::{Heard, LibraryModel, ModelEvent, Order, Page, Solid, Words, made_of, named, page_queries, pages, said, solid, sources};
pub use web::{Encyclopedia, Headline, Searched, article, encyclopedia, headlines, naver, query, read_page, searched, sendable, site};

pub type Object = Map<String, Value>;
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
pub enum Error {
    Value,
    Type,
    Key,
    Index,
    Attribute,
    Syntax,
    Indent,
    Division,
    Overflow,
    Zone,
    MissingState,
    NoModel,
    NoPlan,
    NoSource,
    Date(DateError),
    Pattern(ReError),
}
impl Error {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Value => "ValueError",
            Self::Type => "TypeError",
            Self::Key => "KeyError",
            Self::Index => "IndexError",
            Self::Attribute => "AttributeError",
            Self::Syntax => "SyntaxError",
            Self::Indent => "IndentationError",
            Self::Division => "ZeroDivisionError",
            Self::Overflow => "OverflowError",
            Self::Zone => "ZoneInfoNotFoundError",
            Self::MissingState => "FileNotFoundError",
            Self::NoModel | Self::NoPlan | Self::NoSource => "RuntimeError",
            Self::Date(e) => e.py_exception(),
            Self::Pattern(_) => "PatternError",
        }
    }
}
impl From<DateError> for Error {
    fn from(e: DateError) -> Self {
        Self::Date(e)
    }
}
impl From<ReError> for Error {
    fn from(e: ReError) -> Self {
        Self::Pattern(e)
    }
}

macro_rules! pattern {
    ($pattern:expr) => {{
        static PATTERN: LazyLock<std::result::Result<Re, ReError>> = LazyLock::new(|| Re::new($pattern, Flags::default()));
        PATTERN.as_ref().map_err(|e| Error::Pattern(e.clone()))?
    }};
}
use pattern;

pub fn passages(s: &str, about: &str, budget: i64) -> Result<String> {
    if i64::try_from(s.chars().count()).unwrap_or(i64::MAX) <= budget {
        return Ok(s.to_owned());
    }
    let lower = text::lower(about);
    let mut pairs = BTreeSet::new();
    for m in pattern!(r"\w+").finditer(&lower)? {
        let word = m.group(0).unwrap_or("");
        let mut letters = word.chars().peekable();
        while let Some(first) = letters.next() {
            if let Some(second) = letters.peek() {
                pairs.insert(String::from_iter([first, *second]));
            } else if word.chars().count() == 1 {
                pairs.insert(first.to_string());
            }
        }
    }
    let blocks: Vec<_> = s.split('\n').map(text::strip).filter(|s| !s.is_empty()).collect();
    let mut chosen = BTreeSet::new();
    let mut used = 0usize;
    let mut scores = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let size = block.chars().count();
        if (used as f64) <= budget as f64 * 0.45 {
            chosen.insert(i);
            used = used.saturating_add(size);
        }
        let lower = text::lower(block);
        let hits = pairs.iter().filter(|pair| lower.contains(pair.as_str())).count();
        scores.push((i, hits as f64 / (40.0 + size as f64).sqrt(), size));
    }
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (i, score, size) in scores {
        if i64::try_from(used).unwrap_or(i64::MAX) >= budget || score == 0.0 {
            break;
        }
        if chosen.insert(i) {
            used = used.saturating_add(size);
        }
    }
    let joined =
        chosen.into_iter().filter_map(|i| blocks.get(i)).map(|s| text::slice_chars(s, None, Some(900))).collect::<Vec<_>>().join("\n");
    Ok(text::slice_chars(&joined, None, num::trunc(budget as f64 * 1.2).ok().and_then(|chars| i64::try_from(chars).ok())))
}

pub fn plain(page: &str) -> Result<String> {
    let page = pattern!(r"(?s)<(script|style|svg|noscript)\b.*?</\1>").sub(" ", page)?;
    let page = pattern!(r"</?(?:mark|b|em|strong|span|i|a)\b[^>]*>").sub(" ", &page)?;
    let page = text::html_unescape(&pattern!(r"<[^>]+>").sub("\n", &page)?);
    Ok(page.split('\n').map(|s| text::split(s).join(" ")).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"))
}

pub fn figures(s: &str) -> Result<BTreeSet<String>> {
    let s = s.replace(',', "");
    let mut all = BTreeSet::new();
    for m in pattern!(r"\d+\.\d+").finditer(&s)?.into_iter().chain(pattern!(r"\d+").finditer(&s)?) {
        let n = m.group(0).unwrap_or("").trim_start_matches('0');
        all.insert(if n.is_empty() { "0" } else { n }.to_owned());
    }
    Ok(all)
}

pub fn speaks_of(body: &str, statement: &str) -> Result<bool> {
    if body.chars().filter(|c| ('가'..='힣').contains(c)).count().saturating_mul(5) < body.chars().count() {
        return Ok(true);
    }
    let words = pattern!(r"[가-힣]{2,}|[A-Za-z]{2,}").finditer(statement)?;
    let lower = text::lower(body);
    Ok(words
        .iter()
        .filter(|m| lower.contains(&text::lower(&text::slice_chars(m.group(0).unwrap_or(""), None, Some(2)))))
        .count()
        .saturating_mul(2)
        >= words.len())
}

#[derive(Clone, Copy, Deserialize)]
pub struct Coordinates {
    pub lat: f64,
    pub lon: f64,
}

pub fn kakao_grid(Coordinates { lat, lon }: Coordinates) -> Result<(i128, i128)> {
    let a = 6378137.0;
    let f = 1.0 / 298.257222101;
    let e2 = f * (2.0 - f);
    let (p, d) = (lat.to_radians(), (lon - 127.0).to_radians());
    let arc = |q: f64| {
        a * ((1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0) * q - (3.0 * e2 / 8.0 + 3.0 * e2 * e2 / 32.0) * (2.0 * q).sin()
            + 15.0 * e2 * e2 / 256.0 * (4.0 * q).sin())
    };
    let n = a / (1.0 - e2 * p.sin().powi(2)).sqrt();
    let (t, c, w) = (p.tan().powi(2), e2 / (1.0 - e2) * p.cos().powi(2), d * p.cos());
    let x = n * (w + (1.0 - t + c) * w.powi(3) / 6.0);
    let y = arc(p) - arc(38.0_f64.to_radians()) + n * p.tan() * (w.powi(2) / 2.0 + (5.0 - t + 9.0 * c) * w.powi(4) / 24.0);
    Ok((round((x + 200000.0) * 2.5)?, round((y + 500000.0) * 2.5)?))
}

pub fn km(a: Coordinates, b: Coordinates) -> f64 {
    let (p, q) = (a.lat.to_radians(), b.lat.to_radians());
    let h = ((q - p) / 2.0).sin().powi(2) + p.cos() * q.cos() * ((b.lon - a.lon).to_radians() / 2.0).sin().powi(2);
    12742.0 * h.sqrt().asin()
}

fn num_error(error: num::NumError) -> Error {
    match error {
        num::NumError::Value => Error::Value,
        num::NumError::Overflow => Error::Overflow,
    }
}
fn round(n: f64) -> Result<i128> {
    num::round(n).map_err(num_error)
}

pub fn whereabouts(location: Option<&Object>, digits: i64, saved: impl FnOnce() -> Result<Option<Object>>) -> Result<(f64, f64)> {
    let fallback;
    let spot = if let Some(location) = location.filter(|m| !m.is_empty()) {
        location
    } else {
        fallback = saved()?.unwrap_or_default();
        &fallback
    };
    let coordinate = |key| {
        let v = spot.get(key).ok_or(Error::Key)?;
        let n = if let Some(s) = v.as_str() { num::float_of(s).map_err(num_error)? } else { value::number(v).ok_or(Error::Type)? };
        num::round_to(n, digits).map_err(num_error)
    };
    Ok((coordinate("lat")?, coordinate("lon")?))
}

pub fn full(mut parts: Object) -> Object {
    parts.retain(|_, v| {
        !v.is_null()
            && !matches!(v.as_str(), Some("" | "-"))
            && !v.as_array().is_some_and(Vec::is_empty)
            && !v.as_object().is_some_and(Map::is_empty)
    });
    parts
}

pub fn number(s: &str) -> Result<f64> {
    num::float_of(&s.replace(',', "")).map_err(num_error)
}

pub fn kst(stamp: &str) -> Result<String> {
    let at = DateTime::fromisoformat(stamp)?.timestamp()?;
    Ok(DateTime::from_timestamp_in(at, &zone("Asia/Seoul")?)?.strftime("%Y-%m-%d %H:%M")?)
}

fn zone(name: &str) -> Result<TimeZone> {
    if name.starts_with('/') || name.split('/').any(|p| matches!(p, "." | ".." | "")) && !name.is_empty() {
        return Err(Error::Value);
    }
    static ZONES: LazyLock<BTreeSet<String>> = LazyLock::new(|| jiff::tz::db().available().map(|zone| zone.to_string()).collect());
    if !ZONES.contains(name) {
        return Err(Error::Zone);
    }
    TimeZone::get(name).map_err(|_| Error::Zone)
}

pub fn ahead(name: &str, now: DateTime) -> Result<f64> {
    let at = instant(now)?;
    let delta = f64::from(zone(name)?.to_offset(at).seconds()) - f64::from(zone("Asia/Seoul")?.to_offset(at).seconds());
    Ok(delta / 3600.0)
}

fn instant(now: DateTime) -> Result<jiff::Timestamp> {
    let at = now.timestamp_in(&zone("Asia/Seoul")?)?;
    jiff::Timestamp::from_duration(jiff::SignedDuration::try_from_secs_f64(at).map_err(|_| Error::Value)?).map_err(|_| Error::Value)
}

fn clock(name: &str, now: DateTime) -> Result<DateTime> {
    let at = instant(now)?;
    let offset = Offset::from_seconds(zone(name)?.to_offset(at).seconds())?;
    Ok(DateTime::from_timestamp_offset(at.as_duration().as_secs_f64(), offset)?)
}

pub fn lunar(month: i64, day: i64, year: Option<i64>, today: Date) -> Result<Date> {
    let year = year.filter(|n| *n != 0);
    if !(1..=12).contains(&month) || !(1..=30).contains(&day) {
        return Err(Error::Value);
    }
    let years = 2025_i16..;
    for (y, row) in years.zip(include_str!("lookup/lunar.txt").split_ascii_whitespace()) {
        if year.is_some_and(|n| n != i64::from(y)) {
            continue;
        }
        let part = |a, b| row.get(a..b).ok_or(Error::Value);
        let shift = i64::from_str_radix(part(4, 5)?, 16).map_err(|_| Error::Value)?;
        let bits = i64::from_str_radix(row.get(5..).ok_or(Error::Value)?, 16).map_err(|_| Error::Value)?;
        let mut at = Date::new(y, part(0, 2)?.parse().map_err(|_| Error::Value)?, part(2, 4)?.parse().map_err(|_| Error::Value)?)?;
        let nth = month.saturating_sub(if 0 < shift && shift < month { 0 } else { 1 });
        let days = |i: i64| if u32::try_from(12_i64.saturating_sub(i)).is_ok_and(|at| bits.unbounded_shr(at) & 1 == 1) { 30 } else { 29 };
        if day > days(nth) {
            continue;
        }
        for place in 0..nth {
            at = at.add_days(days(place))?;
        }
        at = at.add_days(day.saturating_sub(1))?;
        if year.is_some() || at >= today {
            return Ok(at);
        }
    }
    Err(Error::Value)
}

pub fn year_named(words: &str, today: Date) -> Result<Option<i16>> {
    let mut years = BTreeSet::new();
    for m in pattern!(r"((?:19|20)\d\d)년").finditer(words)? {
        let year = num::int_of(m.group(1).unwrap_or("")).map_err(num_error)?;
        years.insert(i16::try_from(year).map_err(|_| Error::Overflow)?);
    }
    for m in pattern!("재작년|작년|지난해|올해|금년|내년|내후년").finditer(words)? {
        let delta = match m.group(0) {
            Some("재작년") => -2,
            Some("작년" | "지난해") => -1,
            Some("내년") => 1,
            Some("내후년") => 2,
            _ => 0,
        };
        years.insert(today.year().saturating_add(delta));
    }
    Ok(if years.len() == 1 { years.pop_first() } else { None })
}

pub fn age(born: Date, today: Date) -> i32 {
    let to_come = (today.month(), today.day()) < (born.month(), born.day());
    i32::from(today.year()).saturating_sub(i32::from(born.year())).saturating_sub(i32::from(to_come))
}

pub fn videos_in(node: &Value) -> Vec<&Value> {
    fn walk<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
        if let Some(map) = node.as_object() {
            out.extend(map.get("videoRenderer"));
            for item in map.values() {
                walk(item, out);
            }
        } else if let Some(list) = node.as_array() {
            for item in list {
                walk(item, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(node, &mut out);
    out
}

#[derive(Serialize)]
pub struct Credit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub source: String,
}

pub fn credit(by: &str, terms: &str, source: &str) -> Result<Credit> {
    let terms = if terms.starts_with("CC0") { "CC 0".to_owned() } else { pattern!(r"^CC-(BY[A-Z-]*)-(\d.*)$").sub(r"CC \1 \2", terms)? };
    let by = text::split(&pattern!(r"\(.*?\)").sub(" ", by)?).join(" ");
    Ok(Credit {
        by: (!by.is_empty() && by != source && terms.starts_with("CC BY")).then_some(by),
        source: if terms.starts_with("CC") { format!("{source}, {terms}") } else { source.to_owned() },
    })
}

pub fn gist(v: &Value, room: i64) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| !matches!(k.as_str(), "units" | "history" | "road_line_lon_lat" | "not_found" | "next_hours" | "hours"))
                .map(|(k, v)| (k.clone(), gist(v, room)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(
            a.iter().take(if a.first().is_some_and(|v| value::str(v).contains("value")) { 6 } else { 3 }).map(|v| gist(v, room)).collect(),
        ),
        Value::String(s) => Value::String(text::slice_chars(s, None, Some(room))),
        other => other.clone(),
    }
}

fn field_string(obj: &Object, key: &str) -> String {
    obj.get(key).filter(|v| value::truthy(v)).map(value::str).unwrap_or_default()
}
fn rows(input: Option<Value>, name: &str) -> impl Iterator<Item = Object> {
    let items = match input {
        Some(Value::Array(a)) => a,
        Some(v) if value::truthy(&v) => vec![v],
        _ => Vec::new(),
    };
    let key = name.to_owned();
    items.into_iter().filter_map(move |v| match v {
        Value::Object(mut row) => {
            row.insert(key.clone(), Value::String(field_string(&row, &key)));
            Some(row)
        }
        Value::String(s) => Some(Object::from_iter([(key.clone(), Value::String(s))])),
        _ => None,
    })
}

pub fn shaped(mut plan: Object) -> Object {
    for k in ["wiki", "see", "route"] {
        let names = match plan.remove(k) {
            Some(Value::String(s)) if k != "route" && !s.is_empty() => Object::from_iter([("ko".to_owned(), Value::String(s))]),
            Some(Value::Object(mut o)) => {
                o.retain(|_, v| v.as_str().is_some_and(|s| !s.is_empty()));
                o
            }
            _ => Object::new(),
        };
        plan.insert(k.to_owned(), Value::Object(names));
    }
    for (key, name) in [("web", "query"), ("weather", "place"), ("money", "name"), ("calc", "expr")] {
        let entries = rows(plan.remove(key), name).filter(|r| key == "weather" || r.get(name).is_some_and(value::truthy));
        let output = if key == "web" {
            entries.take(3).filter_map(|mut r| r.remove(name)).collect()
        } else {
            entries
                .map(|mut row| {
                    if key == "weather" {
                        row.insert("day".to_owned(), Value::String(field_string(&row, "day")));
                    }
                    if key == "money" {
                        let months = field_string(&row, "months");
                        let n = if text::isdecimal(&months) {
                            num::int_of(months.trim_start_matches('0'))
                                .unwrap_or_else(|_| if months.chars().all(|c| text::decimal_digit(c) == Some(0)) { 0 } else { 60 })
                                .clamp(1, 60)
                        } else {
                            1
                        };
                        row.insert("months".to_owned(), num::int_value(n));
                    }
                    Value::Object(row)
                })
                .collect()
        };
        plan.insert(key.to_owned(), Value::Array(output));
    }
    for k in ["news", "near", "map", "video", "song"] {
        if let Some(v) = plan.get_mut(k).filter(|v| !v.is_string()) {
            *v = Value::String(String::new());
        }
    }
    plan
}

pub fn discreet(mut plan: Object, ask: &str, have: &Object) -> Result<Object> {
    let public = [
        "now",
        "asked",
        "not_found",
        "cannot",
        "web",
        "news",
        "encyclopedia",
        "encyclopedia_en",
        "weather",
        "money",
        "calculated",
        "route",
        "nearby",
        "map",
        "materials",
        "goods",
    ];
    let own = Value::Object(have.iter().filter(|(k, _)| !public.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect());
    let own = text::lower(&num::json_dumps(&own, false, false, false));
    let ask = text::lower(ask);
    let fit = |v: &Value| -> Result<Option<Value>> {
        let raw = v.as_str().ok_or(Error::Type)?;
        let cut = pattern!(r"\b(?:[A-Z]{1,2}\d{7,}|(?:\d-?){9,})\b").sub("", raw)?;
        let s = text::strip(&cut);
        if s.is_empty() {
            return Ok(None);
        }
        for m in pattern!(r"[^\W\d_]{2,}").finditer(&text::lower(s))? {
            let word = m.group(0).unwrap_or("");
            if own.contains(word) && !ask.contains(&text::slice_chars(word, None, Some(2))) {
                return Ok(None);
            }
        }
        Ok(Some(Value::String(s.to_owned())))
    };
    let web = plan.get("web").ok_or(Error::Key)?.as_array().ok_or(Error::Type)?;
    plan.insert("web".to_owned(), Value::Array(web.iter().map(fit).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect()));
    for key in ["wiki", "see"] {
        let names = plan.get(key).ok_or(Error::Key)?.as_object().ok_or(Error::Attribute)?;
        let mut kept = Object::new();
        for (k, v) in names {
            if let Some(s) = fit(v)? {
                kept.insert(k.clone(), s);
            }
        }
        plan.insert(key.to_owned(), Value::Object(kept));
    }
    for key in ["near", "video"] {
        if let Some(v) = plan.get_mut(key) {
            *v = fit(v)?.unwrap_or_else(|| Value::String(String::new()));
        }
    }
    if let Some(v) = plan.get("news").filter(|v| value::truthy(v)) {
        if let Some(s) = fit(v)? {
            plan.insert("news".to_owned(), s);
        } else {
            plan.remove("news");
        }
    }
    Ok(plan)
}

fn words_of(s: &str) -> Result<BTreeSet<String>> {
    use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};
    let mut previous = ' ';
    let mut words = String::new();
    for letter in s.nfkd() {
        if previous.is_ascii_lowercase() && letter.is_ascii_uppercase() {
            words.push(' ');
        }
        if canonical_combining_class(letter) == 0 {
            words.push(letter);
        }
        previous = letter;
    }
    let lower = text::lower(&words);
    Ok(pattern!(r"\w+")
        .finditer(&lower)?
        .iter()
        .filter_map(|m| m.group(0))
        .filter(|w| !matches!(*w, "the" | "a" | "an" | "of" | "and" | "de" | "la" | "in" | "at"))
        .map(|w| if w.chars().count() >= 4 { w.strip_suffix('s').unwrap_or(w) } else { w }.to_owned())
        .collect())
}

pub fn still_meant<'a>(materials: &'a [Object], see: &Object, in_3d: bool) -> Result<Vec<&'a Object>> {
    let names: Vec<_> = see.values().filter(|v| value::truthy(v)).collect();
    let mut out = Vec::new();
    for m in materials {
        if !in_3d && m.get("kind").ok_or(Error::Key)?.as_str() == Some("map") {
            out.push(m);
            continue;
        }
        let of = m.get("of").ok_or(Error::Key)?;
        let named = names.contains(&of);
        if !in_3d && named {
            out.push(m);
            continue;
        }
        if in_3d && !named {
            continue;
        }
        let video = m.get("kind").ok_or(Error::Key)?.as_str() == Some("video");
        if in_3d && !video {
            out.push(m);
        }
        if !in_3d && video && !names.is_empty() {
            let mut title = None;
            for name in &names {
                let name = words_of(name.as_str().ok_or(Error::Type)?)?;
                if title.is_none() {
                    title = Some(words_of(of.as_str().ok_or(Error::Type)?)?);
                }
                if title.as_ref().is_some_and(|t| name.is_subset(t)) {
                    out.push(m);
                    break;
                }
            }
        }
    }
    Ok(out)
}

/// What the model that plans is told to do, and the two that condense.
pub const PLAN: &str = include_str!("lookup/plan.txt");
pub const DIGEST: &str = include_str!("lookup/digest.txt");
pub const WORK: &str = include_str!("lookup/work.txt");

/// What the planning model is asked (`_plan`).
pub fn plan_question(ask: &str, have: &Object, said: &str, here: &str, now: DateTime) -> Result<String> {
    let mut question = format!("Now: {}", now.strftime("%Y-%m-%d (%A) %H:%M")?);
    if !here.is_empty() {
        question.push_str(&format!("\nThe person is in: {here}"));
    }
    if !have.is_empty() {
        question.push_str(&format!(
            "\nData at hand: {}",
            text::slice_chars(&num::json_dumps(&gist(&Value::Object(have.clone()), 240), false, false, false), None, Some(3500))
        ));
    }
    if !said.is_empty() {
        question.push_str(&format!("\nSaid just before: {}", text::slice_chars(said, Some(-800), None)));
    }
    question.push_str(&format!("\nQuestion: \"{ask}\""));
    Ok(question)
}

/// The plan in an answer, which now and then is one object for each key; `None` when there is none.
pub fn planned(raw: &str) -> Option<Object> {
    let mut out = Object::new();
    let mut rest = raw;
    while let Some((_, tail)) = rest.split_once('{') {
        let at = rest.len().saturating_sub(tail.len()).saturating_sub(1);
        let mut stream = serde_json::Deserializer::from_str(rest.get(at..).unwrap_or("")).into_iter::<Object>();
        let Some(Ok(map)) = stream.next() else { return None };
        out.extend(map);
        rest = rest.get(at.saturating_add(stream.byte_offset())..).unwrap_or("");
    }
    (!out.is_empty()).then(|| shaped(out))
}

pub fn plan(
    ask: &str,
    models: [&str; 2],
    have: &Object,
    said: &str,
    here: &str,
    now: DateTime,
    mut say: impl FnMut(&[&str], &str, &str, usize) -> Result<String>,
) -> Result<Object> {
    let question = plan_question(ask, have, said, here, now)?;
    let [fast, model] = models;
    let both = [fast, model];
    let one = [model];
    for names in [both.as_slice(), one.as_slice()] {
        if let Some(plan) = planned(&say(names, PLAN, &question, 500)?) {
            return Ok(plan);
        }
    }
    Err(Error::NoPlan)
}
