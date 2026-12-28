//! The prompts of `backend/stage/prompts.py`, with `cues.box`/`cues.attr`.
//! The clock is an argument (`now`): `time.strftime` is not called here.

use crate::cues;
use crate::py::date::{DateError, DateTime};
use crate::py::re::{Flags, Re, ReError};
use crate::py::{num, text, value as val};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::fmt;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptError {
    Key,
    Type,
    Attribute,
    Index,
    Value,
    Division,
    Overflow,
    Runtime,
}

impl PromptError {
    pub const fn py_exception(self) -> &'static str {
        match self {
            Self::Key => "KeyError",
            Self::Type => "TypeError",
            Self::Attribute => "AttributeError",
            Self::Index => "IndexError",
            Self::Value => "ValueError",
            Self::Division => "ZeroDivisionError",
            Self::Overflow => "OverflowError",
            Self::Runtime => "RuntimeError",
        }
    }
}

impl fmt::Display for PromptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.py_exception())
    }
}

impl std::error::Error for PromptError {}

impl From<ReError> for PromptError {
    fn from(_: ReError) -> Self {
        Self::Runtime
    }
}

impl From<DateError> for PromptError {
    fn from(error: DateError) -> Self {
        match error {
            DateError::Value => Self::Value,
            DateError::Overflow => Self::Overflow,
            DateError::Os => Self::Runtime,
        }
    }
}

pub type Res<T> = Result<T, PromptError>;

const SYSTEM: &str = include_str!("prompts/SYSTEM.txt");
pub const AT_ONCE: &str = include_str!("prompts/AT_ONCE.txt");
pub const COMPOSITION: &str = include_str!("prompts/COMPOSITION.txt");
pub const NAMES: &str = include_str!("prompts/NAMES.txt");
pub const LIGHT: &str = include_str!("prompts/LIGHT.txt");
pub const LEAD: &str = include_str!("prompts/LEAD.txt");
pub const SCENE_FIRST: &str = include_str!("prompts/SCENE_FIRST.txt");
pub const SCENE_AGAIN: &str = include_str!("prompts/SCENE_AGAIN.txt");
pub const ON_MAP: &str = include_str!("prompts/ON_MAP.txt");
pub const ON_DAY: &str = include_str!("prompts/ON_DAY.txt");
pub const MORE: &str = include_str!("prompts/MORE.txt");
pub const ASIDE: &str = include_str!("prompts/ASIDE.txt");
/// The system prompt of the hand that names the small part.
pub const NAMER: &str = include_str!("prompts/NAMER.txt");
pub const ONCE: [&str; 3] = ["velody", "world", "aside"];
pub const LOOKS: [&str; 2] = ["영상", "사진"];
pub const SERIES: usize = 8;

pub type Box = cues::Box;
pub const FULL: Box = cues::FULL;

#[derive(Clone, Copy)]
pub enum Room {
    Full,
    Placed(Box),
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(from = "(Value, Value)", into = "(Value, Value)")]
pub struct Size {
    pub w: Value,
    pub h: Value,
}

impl From<(Value, Value)> for Size {
    fn from((w, h): (Value, Value)) -> Self {
        Self { w, h }
    }
}

impl From<Size> for (Value, Value) {
    fn from(size: Size) -> Self {
        (size.w, size.h)
    }
}

impl Size {
    pub fn ints(w: i64, h: i64) -> Self {
        Self { w: json!(w), h: json!(h) }
    }
    pub fn num(v: &Value) -> Res<f64> {
        val::number(v).ok_or(PromptError::Type)
    }
}

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn index<'a>(v: &'a Value, key: &str) -> Res<&'a Value> {
    match v.as_object() {
        Some(m) => m.get(key).ok_or(PromptError::Key),
        None => Err(PromptError::Type),
    }
}

fn arr(v: &Value) -> Res<&[Value]> {
    v.as_array().map(Vec::as_slice).ok_or(PromptError::Type)
}

fn elem(items: &[Value], i: usize) -> Res<&Value> {
    items.get(i).ok_or(PromptError::Index)
}

fn fixed0(x: f64) -> String {
    num::fixed(x, 0)
}

fn cue_patterns() -> Res<&'static cues::Patterns> {
    static CUES: LazyLock<std::result::Result<cues::Patterns, String>> = LazyLock::new(cues::Patterns::load);
    CUES.as_ref().map_err(|_| PromptError::Runtime)
}

fn when(now: DateTime) -> Res<String> {
    Ok(now.strftime("%A %d %B %Y, %H:%M")?)
}

fn safe_part(hello: &Value) -> Res<Option<&Map<String, Value>>> {
    match val::some(hello, "safe") {
        Some(v) => v.as_object().map(Some).ok_or(PromptError::Attribute),
        None => Ok(None),
    }
}

fn safe_get<'a>(hello: &'a Value, key: &str, default: &'a Value) -> Res<&'a Value> {
    match safe_part(hello)? {
        Some(m) => Ok(m.get(key).unwrap_or(default)),
        None => Ok(default),
    }
}

pub fn _json(data: &Value) -> String {
    num::json_dumps(data, false, false, false)
}

pub fn safe_size(hello: &Value) -> Res<(i128, i128)> {
    let pick = |key: &str, fallback: i128| -> Res<i128> {
        let from_safe = match safe_part(hello)? {
            Some(m) => m.get(key).filter(|v| val::truthy(v)),
            None => None,
        };
        match from_safe.or_else(|| get(hello, key)) {
            Some(v) => match val::round(v) {
                Some(Ok(i)) => Ok(i),
                Some(Err(num::NumError::Value)) => Err(PromptError::Value),
                Some(Err(num::NumError::Overflow)) => Err(PromptError::Overflow),
                None => Err(PromptError::Type),
            },
            None => Ok(fallback),
        }
    };
    Ok((pick("w", 475)?, pick("h", 751)?))
}

pub fn screen_note(hello: &Value, room: Room) -> Res<String> {
    let (w, h) = safe_size(hello)?;
    match room {
        Room::Full => {
            let dw = json!(475);
            let dh = json!(751);
            Ok(format!(
                "The screen is {}x{} px (viewBox of a full place). Your space for everything else is {}x{} px.",
                val::str(get(hello, "w").unwrap_or(&dw)),
                val::str(get(hello, "h").unwrap_or(&dh)),
                val::str(&num::int_value(w)),
                val::str(&num::int_value(h))
            ))
        }
        Room::Placed(room) => Ok(format!(
            "Other questions are being answered on the same screen right now, each in its own room. Your space is a room of {}x{} px, without visible borders; nothing of yours is \"full\".",
            fixed0(w as f64 * room.2),
            fixed0(h as f64 * room.3)
        )),
    }
}

pub fn size_of(place: &str, hello: &Value) -> Res<Size> {
    match cues::box_(cue_patterns()?, Some(place)) {
        None => {
            let dw = json!(475);
            let dh = json!(751);
            Ok(Size { w: get(hello, "w").cloned().unwrap_or(dw), h: get(hello, "h").cloned().unwrap_or(dh) })
        }
        Some(b) => {
            let (w, h) = safe_size(hello)?;
            Ok(Size {
                w: num::int_value(num::round(b.2 * w as f64).map_err(|e| match e {
                    num::NumError::Value => PromptError::Value,
                    num::NumError::Overflow => PromptError::Overflow,
                })?),
                h: num::int_value(num::round(b.3 * h as f64).map_err(|e| match e {
                    num::NumError::Value => PromptError::Value,
                    num::NumError::Overflow => PromptError::Overflow,
                })?),
            })
        }
    }
}

pub fn fonts_block(catalog: &Value) -> Res<String> {
    let mut rows = Vec::new();
    for f in arr(catalog)? {
        let w = arr(index(f, "weights")?)?;
        let weights = match get(f, "variable") {
            Some(v) if val::truthy(v) => format!("{}-{}", val::str(elem(w, 0)?), val::str(elem(w, 1)?)),
            _ => w.iter().map(val::str).collect::<Vec<_>>().join(","),
        };
        rows.push(format!(
            "- {} [{}; {}] {}",
            val::str(index(f, "family")?),
            val::str(index(f, "category")?),
            weights,
            val::str(index(f, "mood")?)
        ));
    }
    Ok(rows.join("\n"))
}

pub fn system_prompt(catalog: &Value, feelings: &str) -> Res<String> {
    Ok(SYSTEM.replace("{FEELINGS}", feelings).replace("{FONTS}", &fonts_block(catalog)?))
}

fn pair(v: &Value) -> Res<(&Value, &Value)> {
    match v.as_array() {
        Some(a) if a.len() == 2 => Ok((elem(a, 0)?, elem(a, 1)?)),
        Some(_) => Err(PromptError::Value),
        None => Err(PromptError::Type),
    }
}

fn signed_fixed0(x: f64) -> String {
    let s = num::fixed(x, 0);
    if s.starts_with('-') || s == "nan" || s == "inf" || s == "-inf" { s } else { format!("+{s}") }
}

pub fn _drawable(data: &Value, size: Option<Size>, paths: &mut Map<String, Value>) -> Res<Value> {
    if let Some(m) = data.as_object() {
        let mut out = Map::new();
        for (k, v) in m {
            if k != "by_hour" {
                out.insert(k.clone(), _drawable(v, size.clone(), paths)?);
            }
        }
        return Ok(Value::Object(out));
    }
    let Some(items) = data.as_array() else {
        return Ok(data.clone());
    };
    if items.len() >= SERIES
        && items.iter().all(|p| matches!(p.as_array(), Some(a) if a.len() == 2 && val::number(a.first().unwrap_or(&Value::Null)).is_some()))
    {
        return match size {
            Some(s) => _road(data, s, paths),
            None => Ok(Value::String("a line on the map".to_owned())),
        };
    }
    if items.len() >= SERIES
        && items.iter().all(|p| matches!(p.as_array(), Some(a) if a.len() == 2 && val::number(a.get(1).unwrap_or(&Value::Null)).is_some()))
    {
        return _turns(data);
    }
    let mut out = Vec::new();
    for v in items {
        out.push(_drawable(v, size.clone(), paths)?);
    }
    Ok(Value::Array(out))
}

pub fn _road(points: &Value, size: Size, paths: &mut Map<String, Value>) -> Res<Value> {
    let items = arr(points)?;
    let w = val::number(&size.w).ok_or(PromptError::Type)?;
    let h = val::number(&size.h).ok_or(PromptError::Type)?;
    let last = elem(arr(elem(items, 0)?)?, 1)?;
    let radians = val::number(last).ok_or(PromptError::Type)?.to_radians();
    if radians.is_infinite() {
        return Err(PromptError::Value);
    }
    let narrow = radians.cos();
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for p in items {
        let p = arr(p)?;
        let (lon, lat) = (elem(p, 0)?, elem(p, 1)?);
        xs.push(val::number(lon).ok_or(PromptError::Type)? * narrow);
        ys.push(-val::number(lat).ok_or(PromptError::Type)?);
    }
    let (min_x, max_x) = xs.iter().copied().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
    let (min_y, max_y) = ys.iter().copied().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), y| (a.min(y), b.max(y)));
    let span = |a: f64| if a == 0.0 { 1e-6 } else { a };
    let scale = (w * 0.7 / span(max_x - min_x)).min(h * 0.7 / span(max_y - min_y));
    let left = (w - (max_x - min_x) * scale) / 2.0;
    let top = (h - (max_y - min_y) * scale) / 2.0;
    let mut spots = Vec::new();
    for (x, y) in xs.iter().zip(ys.iter()) {
        spots.push(format!("{},{}", fixed0(left + (x - min_x) * scale), fixed0(top + (y - min_y) * scale)));
    }
    let n = paths.len().checked_add(1).ok_or(PromptError::Overflow)?;
    paths.insert(format!("@line{n}"), Value::String(format!("M{}", spots.join(" "))));
    let mut out = Map::new();
    out.insert("from".to_owned(), Value::String(spots.first().cloned().unwrap_or_default()));
    out.insert("to".to_owned(), Value::String(spots.last().cloned().unwrap_or_default()));
    out.insert(
        format!("in viewBox 0 0 {} {}", val::str(&size.w), val::str(&size.h)),
        Value::String(format!("<path d='@line{n}'> is the way on the map, north above")),
    );
    Ok(Value::Object(out))
}

pub fn _turns(series: &Value) -> Res<Value> {
    let items = arr(series)?;
    let mut values: Vec<Value> = Vec::new();
    for p in items {
        values.push(pair(p)?.1.clone());
    }
    let max_at = |pick_max: bool| -> Res<usize> {
        let mut best: Option<usize> = None;
        for (i, v) in values.iter().enumerate() {
            match best {
                None => best = Some(i),
                Some(b) => {
                    let (x, y) = (val::number(v).ok_or(PromptError::Type)?, val::number(elem(&values, b)?).ok_or(PromptError::Type)?);
                    if (pick_max && x > y) || (!pick_max && x < y) {
                        best = Some(i);
                    }
                }
            }
        }
        best.ok_or(PromptError::Value)
    };
    let first = values.first().ok_or(PromptError::Value)?;
    let last = values.last().ok_or(PromptError::Value)?;
    let len = values.len();
    let marks: [(&str, usize); 4] =
        [("first", 0), ("highest", max_at(true)?), ("lowest", max_at(false)?), ("last", len.checked_sub(1).ok_or(PromptError::Index)?)];
    let mut out = Map::new();
    for (mark, i) in marks {
        let (name, _) = pair(elem(items, i)?)?;
        out.insert(mark.to_owned(), Value::String(format!("{}: {}", val::str(name), val::str(elem(&values, i)?))));
    }
    if val::number(first).ok_or(PromptError::Type)? > 0.0 {
        let divisor = val::number(first).ok_or(PromptError::Type)?;
        if divisor == 0.0 {
            return Err(PromptError::Division);
        }
        out.insert(
            "from first to last".to_owned(),
            Value::String(format!("{}%", signed_fixed0((val::number(last).ok_or(PromptError::Type)? / divisor - 1.0) * 100.0))),
        );
    }
    Ok(Value::Object(out))
}

pub fn drawn(cue: &str, data: &Value, size: Size) -> Res<String> {
    if !cue.contains("@line") {
        return Ok(cue.to_owned());
    }
    let mut paths = Map::new();
    _drawable(data, Some(size), &mut paths)?;
    let re = Re::new(r"@line\d+", Flags::EMPTY).map_err(|_| PromptError::Runtime)?;
    let mut out = String::new();
    let mut last = 0usize;
    for m in re.finditer(cue).map_err(|_| PromptError::Runtime)? {
        let Some((s, e)) = m.byte_span(0) else { break };
        out.push_str(cue.get(last..s).unwrap_or(""));
        let key = m.group(0).unwrap_or("");
        match paths.get(key) {
            Some(Value::String(v)) => out.push_str(v),
            Some(_) => return Err(PromptError::Type),
            None => out.push_str("M0 0"),
        }
        last = e;
    }
    out.push_str(cue.get(last..).unwrap_or(""));
    Ok(out)
}

pub fn _named(cue: &str, paths: &Map<String, Value>) -> Res<String> {
    let mut cue = cue.to_owned();
    for (name, path) in paths {
        match path {
            Value::String(p) => cue = cue.replace(p.as_str(), name.as_str()),
            _ => return Err(PromptError::Type),
        }
    }
    Ok(cue)
}

pub fn _standing(parts: &Map<String, Value>, hello: &Value) -> Res<String> {
    let (w, h) = safe_size(hello)?;
    let zero = json!(0);
    let left = safe_get(hello, "x", &zero)?;
    let top = safe_get(hello, "y", &zero)?;
    let mut rows = Vec::new();
    for (name, place) in parts {
        let Some(b) = cues::box_(cue_patterns()?, optional_text(place)?) else {
            continue;
        };
        let (left, top, w, h) =
            (val::number(left).ok_or(PromptError::Type)?, val::number(top).ok_or(PromptError::Type)?, w as f64, h as f64);
        rows.push(format!(
            "{name} x {}-{}, y {}-{}",
            fixed0(left + b.0 * w),
            fixed0(left + (b.0 + b.2) * w),
            fixed0(top + b.1 * h),
            fixed0(top + (b.1 + b.3) * h)
        ));
    }
    Ok(rows.join("; "))
}

fn optional_text(value: &Value) -> Res<Option<&str>> {
    if !val::truthy(value) { Ok(None) } else { value.as_str().map(Some).ok_or(PromptError::Attribute) }
}

fn iterable(value: &Value) -> Res<Vec<Value>> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::Object(map) => Ok(map.keys().cloned().map(Value::String).collect()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        _ => Err(PromptError::Type),
    }
}

fn each(value: Option<&Value>) -> Res<Vec<Value>> {
    value.filter(|v| val::truthy(v)).map_or_else(|| Ok(Vec::new()), iterable)
}

pub fn is_look(label: &str) -> bool {
    LOOKS.iter().any(|suffix| label.ends_with(suffix))
}

pub fn looked_up(data: &Value) -> Res<bool> {
    if !data.is_object() {
        return Err(PromptError::Attribute);
    }
    if get(data, "materials").is_some_and(val::truthy) {
        return Ok(true);
    }
    for label in each(get(data, "pending"))? {
        if is_look(label.as_str().ok_or(PromptError::Attribute)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn _said(ask: &str, data: &Value, now: DateTime) -> Res<String> {
    let data = data.as_object().ok_or(PromptError::Attribute)?;
    let coming = data
        .get("pending")
        .filter(|v| val::truthy(v))
        .map_or_else(String::new, |v| format!("\nStill being looked up and with you in a moment, so claim nothing about it: {}", _json(v)));
    let facts = Value::Object(
        data.iter().filter(|(k, _)| !matches!(k.as_str(), "pending" | "goods")).map(|(k, v)| (k.clone(), v.clone())).collect(),
    );
    let real = if data.contains_key("goods") {
        "\nWhat this is about is sold in shops: it is seen only in its true photos among the materials, as they are. Paint no picture (no data-picture) and change no photo. Where there is no photo, words do it."
    } else if looked_up(&Value::Object(data.clone()))? {
        "\nWhat was looked up is seen as it was found, among the materials: paint no picture (no data-picture), draw what else belongs to it yourself, and change a photo only if he asks for that."
    } else {
        ""
    };
    Ok(format!("He said: \"{ask}\"\nIt is {}.\nTrue: {}{coming}{real}", when(now)?, _json(&facts)))
}

pub fn _choices(choices: &[Value], where_: &str) -> String {
    if choices.is_empty() {
        return String::new();
    }
    let where_ = if where_.is_empty() { String::new() } else { format!(", {where_}") };
    format!(
        "\nHe can answer by touch. Every one of these has to be there{where_}, as a <button data-say> with exactly these words behind it: {}",
        _json(&Value::Array(choices.to_vec()))
    )
}

pub fn _before(before: Option<&[String]>) -> String {
    before
        .filter(|items| !items.is_empty())
        .map_or_else(String::new, |items| format!("\nOn screen until now, about to transform into yours:\n{}", items.join("\n")))
}

pub fn light_prompt(ask: &str, hello: &Value, before: Option<&[String]>, past: &str, now: DateTime) -> Res<String> {
    let other = if past.is_empty() { String::new() } else { format!("\nYour last screen had {past}; this one is composed differently.") };
    Ok(format!(
        "{}\nHe said: \"{ask}\"\nIt is {}.{}{other}\n\n{LIGHT} {AT_ONCE}",
        screen_note(hello, Room::Full)?,
        when(now)?,
        _before(before)
    ))
}

pub fn names_prompt(ask: &str, hello: &Value) -> Res<String> {
    Ok(format!(
        "{}\nHe said: \"{ask}\"\n\nName how the screen will answer, two cues, nothing else. No numbers, no claim.\n{NAMES}\n\n{AT_ONCE}",
        screen_note(hello, Room::Full)?
    ))
}

pub fn more_prompt(ask: &str, data: &Value, hello: &Value, world: &[String], aside: &str, now: DateTime) -> Res<String> {
    let aside = if aside.is_empty() { String::new() } else { ASIDE.replace("{PLACE}", aside) };
    Ok([
        screen_note(hello, Room::Full)?,
        _said(ask, &_drawable(data, None, &mut Map::new())?, now)?,
        format!("On screen already:\n{}", world.join("\n")),
        MORE.replace("{ASIDE}", &aside),
        AT_ONCE.into(),
    ]
    .join("\n\n"))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Event {
    pub clock: String,
    pub title: String,
    #[serde(flatten)]
    pub details: Map<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Day {
    pub events: Vec<Event>,
    #[serde(flatten)]
    pub details: Map<String, Value>,
}

pub fn _days(data: &Value) -> Vec<Day> {
    let Some(days) = get(data, "schedule").and_then(|schedule| get(schedule, "days")) else { return Vec::new() };
    match serde_json::from_value::<Vec<Day>>(days.clone()) {
        Ok(days) if days.len() == 1 || days.iter().all(|day| day.details.contains_key("day") && day.details.contains_key("weekday")) => {
            days
        }
        _ => Vec::new(),
    }
}

pub fn _day(day: &Day, places: bool) -> Vec<String> {
    day.events
        .iter()
        .map(|e| {
            let mut row = format!("{} {}", e.clock, e.title);
            if places && let Some(place) = e.details.get("place").filter(|place| val::truthy(place)) {
                row.push_str(&format!(" ({})", val::str(place)));
            }
            row
        })
        .collect()
}

pub fn entries(data: &Value) -> Res<Vec<String>> {
    let days = _days(data);
    if let [day] = days.as_slice() {
        return Ok(_day(day, true));
    }
    if !days.is_empty() {
        return Ok(days
            .iter()
            .filter(|day| !day.events.is_empty())
            .map(|day| {
                format!(
                    "{} {}: {}",
                    val::str(day.details.get("day").unwrap_or(&Value::Null)),
                    val::str(day.details.get("weekday").unwrap_or(&Value::Null)),
                    _day(day, false).join(", ")
                )
            })
            .collect());
    }
    let web = get(data, "web").filter(|v| val::truthy(v));
    if web.is_some_and(|v| !v.is_object()) {
        return Err(PromptError::Attribute);
    }
    let mut lists: Vec<(Value, Value, Vec<String>)> = Vec::new();
    for fact in each(web.and_then(|web| get(web, "facts")))? {
        let map = fact.as_object().ok_or(PromptError::Attribute)?;
        let source = map.get("source").unwrap_or(&Value::Null);
        let at = map.get("at").unwrap_or(&Value::Null);
        if source.is_object() || source.is_array() || at.is_object() || at.is_array() {
            return Err(PromptError::Type);
        }
        let row = format!("{}: {}", val::str(map.get("what").unwrap_or(&Value::Null)), val::str(map.get("value").unwrap_or(&Value::Null)));
        if let Some((_, _, rows)) = lists.iter_mut().find(|(s, a, _)| py_eq(s, source) && py_eq(a, at)) {
            rows.push(row);
        } else {
            lists.push((source.clone(), at.clone(), vec![row]));
        }
    }
    Ok(lists
        .into_iter()
        .rev()
        .max_by_key(|(_, _, rows)| rows.len())
        .map(|(_, _, rows)| rows)
        .filter(|rows| rows.len() > 3)
        .unwrap_or_default())
}

fn py_eq(a: &Value, b: &Value) -> bool {
    match (val::number(a), val::number(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

pub fn one_day(data: &Value) -> Vec<Event> {
    let days = _days(data);
    if days.len() == 1 { days.into_iter().next().map(|day| day.events).unwrap_or_default() } else { Vec::new() }
}

fn html(s: &str) -> String {
    text::html_escape(s)
}

fn or_empty(value: Option<&Value>) -> Res<&str> {
    value.filter(|v| val::truthy(v)).map_or(Ok(""), |v| v.as_str().ok_or(PromptError::Attribute))
}

pub fn day_cue(data: &Value, place: &str, hello: &Value) -> Res<String> {
    let events = one_day(data);
    let size = size_of(place, hello)?;
    let (w, h) = (val::number(&size.w).ok_or(PromptError::Type)?, val::number(&size.h).ok_or(PromptError::Type)?);
    let room = (h / 27.0).floor().max(2.0);
    let shown = if room >= events.len() as f64 {
        events.len()
    } else {
        let room = num::round(room).map_err(|_| PromptError::Overflow)?;
        usize::try_from(room).map_err(|_| PromptError::Overflow)?.saturating_sub(1)
    };
    let more = events.len().saturating_sub(shown);
    let rows = shown.saturating_add(usize::from(more != 0));
    if rows == 0 {
        return Err(PromptError::Division);
    }
    let high = (h / rows as f64).min(60.0);
    let (size_px, wide) = ((high * 0.44).min(w / 22.0).min(25.0), w > 520.0);
    let extra = if wide { " minmax(0,auto)" } else { "" };
    let grid = format!(
        "display:grid;grid-template-columns:{}px minmax(0,1fr){extra};column-gap:{}px;align-items:center",
        fixed0(6.6 * size_px),
        fixed0(size_px * 0.8)
    );
    let cut = "overflow:hidden;text-overflow:ellipsis;white-space:nowrap";
    let mut out = String::new();
    let row_height = fixed0(high - 5.0);
    for e in events.iter().take(shown) {
        let state = e.details.get("state").and_then(Value::as_str);
        let now = state == Some("하는 중");
        let opacity = if state == Some("지났다") { "0.5" } else { "1" };
        let where_ = if wide || high > 48.0 {
            format!(
                r#"<span style="{cut};font-size:{}px;font-weight:400;opacity:.75{}">{}</span>"#,
                fixed0(size_px * 0.72),
                if wide { "" } else { ";display:block" },
                html(or_empty(e.details.get("place"))?)
            )
        } else {
            String::new()
        };
        let contents = if wide { format!("</span>{where_}") } else { format!("{where_}</span>") };
        let (ink, opacity_bg) = if now { ("--ink", 16) } else { ("--ground", 62) };
        out.push_str(&format!(concat!(r#"<div style="{};height:{}px;margin-bottom:5px;padding:0 {}px;border-radius:10px;border-left:4px solid color-mix(in srgb,var(--ink) 45%,var(--c1));"#,
            r#"background:color-mix(in srgb,var({}) {}%,transparent);opacity:{}"><b style="font-variant-numeric:tabular-nums;white-space:nowrap">{}</b><span style="{};font-weight:600">{}{}</div>"#),
            grid, row_height, fixed0(size_px * 0.7), ink, opacity_bg, opacity, html(&e.clock), cut, html(&e.title), contents));
    }
    if more > 0 {
        out.push_str(&format!(r#"<div style="height:{row_height}px;opacity:.75;text-align:center">외 {more}개</div>"#));
    }
    Ok(format!(
        r#"<cue id="main" place="{place}"><div data-day style="width:{}px;font-size:{}px;line-height:1.3;color:var(--ink)">{out}</div></cue>"#,
        val::str(&size.w),
        fixed0(size_px)
    ))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Material(pub Map<String, Value>);

impl Material {
    fn field(&self, name: &str) -> Res<&Value> {
        self.0.get(name).ok_or(PromptError::Key)
    }
    fn is(&self, kind: &str) -> Res<bool> {
        Ok(self.field("kind")?.as_str() == Some(kind))
    }
}

fn material(value: Value) -> Res<Material> {
    match value {
        Value::Object(map) => Ok(Material(map)),
        _ => Err(PromptError::Type),
    }
}

pub fn figure(material: &Material, style: &str) -> Res<String> {
    let style = if style.is_empty() { String::new() } else { format!(" style=\"{style}\"") };
    Ok(format!(r#"<figure data-material="{}"{style}></figure>"#, val::str(material.field("key")?)))
}

pub fn credit(material: &Material) -> String {
    let mut words = Vec::new();
    for key in ["by", "license", "source"] {
        if let Some(value) = material.0.get(key).filter(|v| val::truthy(v)) {
            let word = val::str(value);
            if !words.contains(&word) {
                words.push(word);
            }
        }
    }
    words.join(" · ")
}

fn minus_px(v: &Value, n: i64) -> Res<String> {
    if let Some(i) = val::int(v) {
        return Ok(i.saturating_sub(i128::from(n)).to_string());
    }
    Ok(num::float_str(val::number(v).ok_or(PromptError::Type)? - n as f64))
}

pub fn thing_figure(material: &Material, place: &str, hello: &Value) -> Res<String> {
    let size = size_of(place, hello)?;
    figure(material, &format!("width:{}px;height:{}px;margin:0", val::str(&size.w), minus_px(&size.h, 26)?))
}

pub fn shown(data: &Value, thing: Option<&Material>) -> Res<Vec<Material>> {
    let Some(thing) = thing.filter(|thing| !thing.0.is_empty()) else { return Ok(Vec::new()) };
    let mut photos = Vec::new();
    for photo in each(get(data, "materials"))? {
        if !thing.is("photo")? {
            continue;
        }
        let photo = material(photo)?;
        if photo.is("photo")? {
            let key = photo.0.get("of").unwrap_or(&Value::Null);
            if key.is_array() || key.is_object() {
                return Err(PromptError::Type);
            }
            if !photos.iter().any(|(old, _)| py_eq(old, key)) {
                photos.push((key.clone(), photo));
            }
        }
    }
    let mut out = Vec::new();
    for name in each(get(data, "goods"))? {
        if name.is_array() || name.is_object() {
            return Err(PromptError::Type);
        }
        if out.len() < 3
            && let Some((_, photo)) = photos.iter().find(|(key, _)| py_eq(key, &name))
        {
            out.push(photo.clone());
        }
    }
    if out.is_empty() {
        out.push(thing.clone());
    }
    Ok(out)
}

fn divided_px(value: &Value, n: usize, subtract: i64) -> Res<String> {
    if let Some(i) = val::int(value) {
        return Ok(i.checked_div_euclid(n as i128).ok_or(PromptError::Division)?.saturating_sub(i128::from(subtract)).to_string());
    }
    Ok(num::float_str((val::number(value).ok_or(PromptError::Type)? / n as f64).floor() - subtract as f64))
}

pub fn thing_cue(things: &[Material], place: &str, hello: &Value) -> Res<String> {
    let first = things.first().ok_or(PromptError::Index)?;
    let begin = format!(r#"<cue id="thing" layer="art" place="{place}">"#);
    if first.is("video")? {
        return Ok(format!("{begin}{}</cue>", figure(first, "")?));
    }
    let size = size_of(place, hello)?;
    let w = val::str(&size.w);
    if things.len() == 1 {
        return Ok(format!(
            r#"{begin}<div style="width:{w}px;text-align:center">{}<div style="font-size:15px;line-height:26px">{}</div></div></cue>"#,
            thing_figure(first, place, hello)?,
            html(&credit(first))
        ));
    }
    let across = val::number(&size.w).ok_or(PromptError::Type)? >= val::number(&size.h).ok_or(PromptError::Type)?;
    let (wide, high) = if across {
        (divided_px(&size.w, things.len(), 8)?, minus_px(&size.h, 44)?)
    } else {
        (w.clone(), divided_px(&size.h, things.len(), 50)?)
    };
    let under = r#"<div style="font-size:15px;line-height:22px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">"#;
    let mut cells = String::new();
    for m in things {
        let figure = figure(m, &format!("width:{wide}px;height:{high}px;margin:0"))?;
        cells.push_str(&format!(
            r#"<div style="width:{wide}px">{figure}{under}<b>{}</b></div>{under}{}</div></div>"#,
            html(or_empty(m.0.get("of"))?),
            html(&credit(m))
        ));
    }
    Ok(format!(
        r#"{begin}<div style="width:{w}px;display:flex;flex-direction:{};justify-content:space-between;gap:6px;text-align:center">{cells}</div></cue>"#,
        if across { "row" } else { "column" }
    ))
}

fn first_material(data: &Value, kind: &str) -> Res<Option<Material>> {
    if !data.is_object() {
        return Err(PromptError::Attribute);
    }
    for item in each(get(data, "materials"))? {
        let m = material(item)?;
        if m.is(kind)? {
            return Ok(Some(m));
        }
    }
    Ok(None)
}

pub fn the_map(data: &Value) -> Res<Option<Material>> {
    first_material(data, "map")
}

pub fn map_cues(material: &Material, lead: Box, hello: &Value) -> Res<Vec<String>> {
    let zero = json!(0);
    let top = val::number(safe_get(hello, "y", &zero)?).ok_or(PromptError::Type)?;
    let h = safe_size(hello)?.1;
    let screen_h = val::number(index(hello, "h")?).ok_or(PromptError::Type)?;
    if screen_h == 0.0 {
        return Err(PromptError::Division);
    }
    let foot = (top + (lead.1 + lead.3) * h as f64) / screen_h * 100.0;
    Ok(vec![
        format!(r#"<cue id="world" layer="back" place="full">{}</cue>"#, figure(material, "")?),
        format!(
            r#"<cue id="veil" layer="art" place="full"><svg viewBox="0 0 1 1" style="background:var(--ground);opacity:.86;mask-image:linear-gradient(#000 {}%,#0000 {}%)"></svg></cue>"#,
            fixed0(foot),
            fixed0(foot + 9.0)
        ),
        format!(
            r#"<cue id="credit" place="0 0.97 1 0.03" align="end end"><span style="padding:0 .4em;color:var(--ink);background:color-mix(in srgb,var(--ground) 80%,transparent)">{}</span></cue>"#,
            html(material.field("source")?.as_str().ok_or(PromptError::Attribute)?)
        ),
    ])
}

pub fn thing_brief(material: &Material, brief: &str, place: &str, hello: &Value) -> Res<String> {
    Ok(format!(
        "{brief} It holds {}, in just this size, with nothing in front of it, and in small type where it comes from: {}.",
        thing_figure(material, place, hello)?,
        credit(material)
    ))
}

pub fn opening_prompt(
    ask: &str,
    data: &Value,
    hello: &Value,
    light: &str,
    choices: &[Value],
    optional: bool,
    now: DateTime,
) -> Res<String> {
    let mut parts =
        vec![screen_note(hello, Room::Full)?, _said(ask, &_drawable(data, None, &mut Map::new())?, now)? + &_choices(choices, "later")];
    if optional {
        parts.push("Your voice answers this already. Show something only if it gives him more than the voice does; a small gesture of yourself can be enough. Otherwise write nothing at all.".into());
    }
    if the_map(data)?.is_some() {
        parts.push(ON_MAP.into());
    }
    if !one_day(data).is_empty() {
        parts.push(ON_DAY.into());
    }
    let scene = if optional {
        SCENE_FIRST.into()
    } else {
        let light = if light.is_empty() { "goes up this moment".into() } else { format!("is up: {light}") };
        SCENE_AGAIN.replace("{LIGHT}", &light)
    };
    parts.push(LEAD.replace("{SCENE}", &scene));
    parts.push(AT_ONCE.into());
    Ok(parts.join("\n\n"))
}

pub fn _whole(hand_id: &str, data: &Value, choices: &[Value]) -> Res<String> {
    if hand_id == "main" {
        let rows = entries(data)?;
        if !rows.is_empty() {
            let mut out = format!("\nHe asked for this list, so every entry stands in your part: {}", _json(&json!(rows)));
            if get(data, "goods").is_some()
                && let Some(photo) = first_material(data, "photo")?
            {
                out.push_str(&format!("\nAbove the list, large, the true photo of it: {}.", figure(&photo, "")?));
            }
            return Ok(out);
        }
    }
    Ok(if hand_id == "choices" { _choices(choices, "") } else { String::new() })
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Hand {
    pub hand_id: String,
    pub place: String,
    pub brief: String,
    pub choices: Vec<Value>,
    pub standing: Option<Map<String, Value>>,
}

fn standing(hand: &Hand, hello: &Value) -> Res<String> {
    if let Some(parts) = &hand.standing { _standing(parts, hello) } else { Ok(String::new()) }
}

pub fn hand_prompt(ask: &str, data: &Value, hello: &Value, world: &[String], hand: &Hand, others: &[String], now: DateTime) -> Res<String> {
    let Hand { hand_id, place, brief, choices, .. } = hand;
    let kind = if hand_id == "velody" {
        r#"Your cue is <cue op="velody" id="velody" ...>: your body and face are drawn by the stage, you add what the moment gives you."#
            .into()
    } else if cues::box_(cue_patterns()?, Some(place)).is_none() {
        format!(
            r#"Your cue is <cue id="{hand_id}" layer="back" place="full">. All the others stand in front of you, in px of your picture: {}. There, stay calm and clearly apart in lightness from the ink of the scene; no edge of yours runs through them. No words."#,
            standing(hand, hello)?
        )
    } else {
        format!(r#"Your cue is <cue id="{hand_id}" place="{place}" ...>. No scene, no velody."#)
    };
    let size = size_of(place, hello)?;
    let listed = hand_id == "main" && !entries(data)?.is_empty();
    let brief = if listed {
        "The list, one row each, in the type and colours of this subject.".into()
    } else if hand_id == "main" {
        format!("{brief} It has no words and no figures.")
    } else {
        brief.clone()
    };
    let limit = if listed {
        1600
    } else if ONCE.contains(&hand_id.as_str()) {
        1000
    } else {
        700
    };
    let mut parts = vec![
        screen_note(hello, Room::Full)?,
        _said(ask, &_drawable(data, Some(size.clone()), &mut Map::new())?, now)? + &_whole(hand_id, data, choices)?,
        format!("On screen already:\n{}", world.join("\n")),
    ];
    if !others.is_empty() {
        parts.push(format!("Being drawn by your other hands, not by you:\n{}", others.join("\n")));
    }
    parts.push(format!(
        "You are one hand and draw one part: \"{hand_id}\", {}x{} px. {brief}\n{kind}",
        val::str(&size.w),
        val::str(&size.h)
    ));
    parts.push(format!(
        "Send this one cue, under {limit} characters, whole and beautiful in its essential form, its words large. {AT_ONCE}"
    ));
    Ok(parts.join("\n\n"))
}

pub fn richer_prompt(
    ask: &str,
    data: &Value,
    hello: &Value,
    hand: &Hand,
    mine: &[String],
    around: &[String],
    now: DateTime,
) -> Res<String> {
    let Hand { hand_id, place, brief, choices, .. } = hand;
    let size = size_of(place, hello)?;
    let mut paths = Map::new();
    let facts = _drawable(data, Some(size.clone()), &mut paths)?;
    let mut parts = vec![
        screen_note(hello, Room::Full)?,
        _said(ask, &facts, now)? + &_whole(hand_id, data, choices)?,
        format!("Around you on the screen:\n{}", around.join("\n")),
    ];
    let mine = mine.iter().map(|cue| _named(cue, &paths)).collect::<Res<Vec<_>>>()?;
    parts.push(format!(
        "Your part is \"{hand_id}\", {}x{} px: {brief}\nThis is what you put up in the first seconds:\n{}",
        val::str(&size.w),
        val::str(&size.h),
        mine.join("\n")
    ));
    if cues::box_(cue_patterns()?, Some(place)).is_none() {
        parts.push(format!("The others stand in front of you at {} px: calm there, and no edge through them.", standing(hand, hello)?));
    }
    parts.push(format!("Now give it more life and depth: matter, light, texture, a slow movement, the detail that makes him look again. What is there stays where it is, with its shapes, its words and their size. A glow is one ellipse with a gradient of its own that has faded out before its edge. Send it again as one cue with the same id, op, layer and place, at most 1600 characters. {AT_ONCE}"));
    Ok(parts.join("\n\n"))
}

pub fn revise_prompt(ask: &str, data: &Value, hello: &Value, room: Room, shown: &[String], why: &str, now: DateTime) -> Res<String> {
    let facts = _drawable(data, Some(Size::ints(400, 200)), &mut Map::new())?;
    Ok([screen_note(hello, room)?, _said(ask, &facts, now)?, format!("Your answer as it stands on the screen:\n{}", shown.join("\n")), format!("{why} Send again, with the same id, only the cues that have to change, and <cue op=\"remove\" id=\"...\"></cue> for what has no place any more. The rest stays as it is. The most important change first, under 2500 characters in all. {AT_ONCE}")].join("\n\n"))
}

pub fn unify(cue: &str) -> Res<String> {
    static RE: LazyLock<Res<Re>> =
        LazyLock::new(|| Re::new(r#"(?:palette|ink|bg)="[^"]*""#, Flags::EMPTY).map_err(|_| PromptError::Runtime));
    let found = RE.as_ref().map_err(|e| *e)?.finditer(cue).map_err(|_| PromptError::Runtime)?;
    Ok(found.iter().filter_map(|m| m.group(0)).collect::<Vec<_>>().join(" "))
}

pub fn composition(now: &Map<String, Value>, great: &str) -> Res<String> {
    let mut parts = Vec::new();
    for (id, what) in [("lead", "words"), (great, "great picture"), ("velody", "Velody")] {
        if let Some(cue) = now.get(id) {
            let cue = cue.as_str().ok_or(PromptError::Type)?;
            parts.push(format!("its {what} at {}", cues::attr(cue_patterns()?, cue, "place")?.as_deref().unwrap_or("None")));
        }
    }
    Ok(parts.join(", "))
}

pub fn neighbours(hands: &Map<String, Value>, but: &str) -> Res<Vec<String>> {
    let mut out = Vec::new();
    for (name, hand) in hands {
        let hand = iterable(hand)?;
        let [place, brief] = hand.as_slice() else { return Err(PromptError::Value) };
        if name != but {
            out.push(format!(r#"- id="{name}" place="{}" {}"#, val::str(place), val::str(brief)));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_uses_the_supplied_clock() -> Res<()> {
        let data = json!({"pending": ["사진"], "goods": [], "answer": true});
        let now = DateTime::fromisoformat("2026-01-01T00:00:00")?;
        assert_eq!(
            _said("테스트", &data, now)?,
            concat!(
                "He said: \"테스트\"\nIt is Thursday 01 January 2026, 00:00.\nTrue: {\"answer\": true}",
                "\nStill being looked up and with you in a moment, so claim nothing about it: [\"사진\"]",
                "\nWhat this is about is sold in shops: it is seen only in its true photos among the materials, as they are. ",
                "Paint no picture (no data-picture) and change no photo. Where there is no photo, words do it."
            )
        );
        Ok(())
    }

    #[test]
    fn supplied_clock_reaches_every_prompt() -> Res<()> {
        let now = DateTime::fromisoformat("2026-01-01T00:00:00")?;
        let hello = json!({});
        let facts = json!({});
        let hand = Hand { hand_id: "main".into(), place: "0 0 1 1".into(), brief: "test".into(), choices: Vec::new(), standing: None };
        for prompt in [
            light_prompt("test", &hello, None, "", now)?,
            opening_prompt("test", &facts, &hello, "", &[], false, now)?,
            more_prompt("test", &facts, &hello, &[], "", now)?,
            hand_prompt("test", &facts, &hello, &[], &hand, &[], now)?,
            richer_prompt("test", &facts, &hello, &hand, &[], &[], now)?,
            revise_prompt("test", &facts, &hello, Room::Full, &[], "", now)?,
        ] {
            assert!(prompt.contains("\nIt is Thursday 01 January 2026, 00:00.\n"));
        }
        Ok(())
    }
}
