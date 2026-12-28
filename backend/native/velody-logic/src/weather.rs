//! Pure forecasts, chart rows and weather formatting from `backend/weather.py`.

use crate::phrases::hour_ko;
use crate::py::{date::Date, num, text};
use regex::Regex;
use serde::Serialize;
use serde_json::{Number, Value};
use std::borrow::Cow;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeatherError {
    InvalidField(String),
    /// An answer the forecast cannot be told from, in our own words.
    Unusable(String),
    Attribute,
    Index,
    Key,
    Overflow,
    Type,
    Value,
}

impl WeatherError {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::InvalidField(_) | Self::Unusable(_) => "WeatherError",
            Self::Attribute => "AttributeError",
            Self::Index => "IndexError",
            Self::Key => "KeyError",
            Self::Overflow => "OverflowError",
            Self::Type => "TypeError",
            Self::Value => "ValueError",
        }
    }
}

impl std::fmt::Display for WeatherError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Self::InvalidField(name) = self {
            return write!(f, "weather response has invalid {name}");
        }
        if let Self::Unusable(why) = self {
            return f.write_str(why);
        }
        f.write_str(self.name())
    }
}

impl std::error::Error for WeatherError {}

impl From<num::NumError> for WeatherError {
    fn from(error: num::NumError) -> Self {
        match error {
            num::NumError::Overflow => Self::Overflow,
            num::NumError::Value => Self::Value,
        }
    }
}

type Result<T, E = WeatherError> = std::result::Result<T, E>;

fn special_float(value: &Value) -> Option<f64> {
    let map = value.as_object()?;
    if map.len() != 1 {
        return None;
    }
    map.get("$float")?.as_str().and_then(|s| num::float_of(s).ok())
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_bool().map(f64::from)).or_else(|| special_float(value))
}

pub fn condition_from_code(code: &Value) -> Result<&'static str> {
    let value = if let Some(s) = code.as_str() {
        num::int_of(s).ok()
    } else if let Some(n) = number(code) {
        if n.is_infinite() {
            return Err(WeatherError::Overflow);
        }
        if (0.0..100.0).contains(&n) { num::round(n.trunc()).ok() } else { None }
    } else {
        None
    };
    Ok(match value {
        Some(2) => "partly_cloudy",
        Some(3) => "cloudy",
        Some(65 | 82) => "heavy_rain",
        Some(4..=49) => "fog",
        Some(50..=59) => "drizzle",
        Some(60..=69 | 80..=84) => "rain",
        Some(70..=79 | 85..=89) => "snow",
        Some(90..=99) => "thunderstorm",
        Some(_) | None => "clear",
    })
}

#[derive(Clone, Copy)]
pub enum Coordinate {
    Integer(i128),
    Float(f64),
}

impl std::fmt::Display for Coordinate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Integer(n) => write!(f, "{n}"),
            Self::Float(n) => f.write_str(&num::float_str(*n)),
        }
    }
}

pub fn forecast_url(lat: Coordinate, lon: Coordinate) -> String {
    format!(
        concat!(
            "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}",
            "&current=temperature_2m,apparent_temperature,relative_humidity_2m,",
            "precipitation,weather_code,wind_speed_10m,is_day",
            "&hourly=temperature_2m,precipitation_probability,weather_code,wind_speed_10m",
            "&forecast_days=7&timezone=auto&wind_speed_unit=ms"
        ),
        lat = lat,
        lon = lon
    )
}

pub fn reverse_url(lat: Coordinate, lon: Coordinate) -> String {
    // The only form-unsafe character in the Python spelling of a number is an exponent's plus sign.
    let lat = lat.to_string().replace('+', "%2B");
    let lon = lon.to_string().replace('+', "%2B");
    format!("https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat={lat}&lon={lon}&accept-language=ko&zoom=10")
}

pub fn as_float(value: &Value, name: &str) -> Result<f64> {
    number(value).or_else(|| value.as_str().and_then(|s| num::float_of(s).ok())).ok_or_else(|| WeatherError::InvalidField(name.to_owned()))
}

pub fn wind_to_ms(value: f64, unit: Option<&str>) -> f64 {
    let unit = text::lower(unit.unwrap_or(""));
    if unit.contains("km") {
        value / 3.6
    } else if unit.contains("mph") {
        value * 0.44704
    } else if unit.contains("kn") || unit.ends_with("kt") {
        value * 0.514444
    } else {
        value
    }
}

pub fn hour_label(stamp: &str) -> String {
    match num::int_of(&text::slice_chars(stamp, Some(11), Some(13))) {
        Ok(hour) => format!("{hour:02}시"),
        Err(_) => stamp.to_owned(),
    }
}

pub fn day_offsets(when: Option<&str>, today: Date) -> Vec<i64> {
    let when = when.unwrap_or("").replace(' ', "");
    match when.as_str() {
        "내일" | "나일" => vec![1],
        "모레" | "모래" => vec![2],
        "글피" => vec![3],
        _ if when.contains("주말") => {
            let saturday = 5_i64.saturating_sub(today.weekday()).rem_euclid(7);
            vec![saturday, saturday.saturating_add(1)]
        }
        "이번주" | "일주일" | "한주" => (0..7).collect(),
        _ => {
            for (name, weekday) in
                [("월요일", 0_i64), ("화요일", 1), ("수요일", 2), ("목요일", 3), ("금요일", 4), ("토요일", 5), ("일요일", 6)]
            {
                if when.starts_with(name) {
                    let offset = weekday.saturating_sub(today.weekday()).rem_euclid(7);
                    return vec![if offset == 0 { 7 } else { offset }];
                }
            }
            vec![0]
        }
    }
}

const FALLS: [&str; 5] = ["drizzle", "rain", "snow", "heavy_rain", "thunderstorm"];

struct Span<'a> {
    start: &'a Value,
    end: &'a Value,
    rank: usize,
    chance: f64,
    malformed: bool,
}

impl<'a> Span<'a> {
    fn emit(self, out: &mut Vec<(&'static str, &'a Value, &'a Value)>) -> Result<()> {
        if self.chance >= 30.0 {
            if self.malformed {
                return Err(WeatherError::Value);
            }
            let condition = FALLS.get(self.rank).ok_or(WeatherError::Index)?;
            out.push((condition, self.start, self.end));
        }
        Ok(())
    }
}

fn same_span(hour: &Value, end: &Value) -> Result<bool> {
    let integer = |v: &Value| v.as_i64().map(i128::from).or_else(|| v.as_u64().map(i128::from));
    if let (Some(hour), Some(end)) = (integer(hour), integer(end)) {
        return Ok(hour.saturating_sub(end) <= 2);
    }
    Ok(number(hour).ok_or(WeatherError::Type)? - number(end).ok_or(WeatherError::Type)? <= 2.0)
}

pub fn falls(hours: &[Value]) -> Result<Vec<(&'static str, &Value, &Value)>> {
    let mut out = Vec::new();
    let mut span: Option<Span<'_>> = None;
    for row in hours {
        let items = match row {
            Value::Array(items) => items,
            Value::String(s) if s.chars().nth(1).is_none() => return Err(WeatherError::Index),
            Value::String(_) => continue,
            _ => return Err(WeatherError::Type),
        };
        let Some(rank) = items.get(1).ok_or(WeatherError::Index)?.as_str().and_then(|c| FALLS.iter().position(|&f| f == c)) else {
            continue;
        };
        let hour = items.first().ok_or(WeatherError::Index)?;
        let chance = items.last().and_then(number).ok_or(WeatherError::Type)?;
        if let Some(previous) = &mut span
            && same_span(hour, previous.end)?
        {
            previous.end = hour;
            previous.rank = previous.rank.max(rank);
            // Python max keeps its first value if neither value compares greater (including NaN).
            if chance > previous.chance {
                previous.chance = chance;
            }
            previous.malformed |= items.len() != 3;
        } else {
            if let Some(previous) = span.take() {
                previous.emit(&mut out)?;
            }
            span = Some(Span { start: hour, end: hour, rank, chance, malformed: items.len() != 3 });
        }
    }
    if let Some(span) = span {
        span.emit(&mut out)?;
    }
    Ok(out)
}

fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
    }
}

fn string(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(s) => Cow::Borrowed(s),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        Value::Number(n) => match n.as_f64().filter(|_| n.is_f64()) {
            Some(n) => num::float_str(n).into(),
            None => n.to_string().into(),
        },
        Value::Array(items) => format!("[{}]", items.iter().map(repr).collect::<Vec<_>>().join(", ")).into(),
        Value::Object(map) => match special_float(value) {
            Some(n) => num::float_str(n).into(),
            None => {
                format!("{{{}}}", map.iter().map(|(k, v)| format!("{}: {}", text::repr_str(k), repr(v))).collect::<Vec<_>>().join(", "))
                    .into()
            }
        },
    }
}

fn repr(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(s) => text::repr_str(s).into(),
        _ => string(value),
    }
}

// The case codec represents dictionaries with non-string keys as a list of pairs.
fn mapping(value: &Value) -> bool {
    value.is_object()
        || value
            .as_array()
            .is_some_and(|items| !items.is_empty() && items.iter().all(|item| item.as_array().is_some_and(|pair| pair.len() == 2)))
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    if let Some(map) = value.as_object() {
        map.get(key)
    } else {
        value.as_array()?.iter().rev().filter_map(Value::as_array).find_map(|pair| match pair.as_slice() {
            [k, v] if k.as_str() == Some(key) => Some(v),
            _ => None,
        })
    }
}

fn sample(row: Option<&Value>, index: usize) -> Result<Option<Cow<'_, Value>>> {
    let Some(row) = row.filter(|v| truth(v)) else { return Ok(None) };
    let cell = match row {
        Value::Array(values) => values.get(index).map(Cow::Borrowed),
        Value::String(s) => s.chars().nth(index).map(|c| Cow::Owned(Value::String(c.to_string()))),
        Value::Object(map) if index >= map.len() => None,
        Value::Object(_) => return Err(WeatherError::Key),
        _ => return Err(WeatherError::Type),
    };
    Ok(cell.filter(|v| !v.is_null()))
}

fn rounded_temp(value: &Value) -> Result<Value> {
    match value {
        Value::Number(n) if !n.is_f64() => Ok(value.clone()),
        _ => {
            let n = number(value).ok_or(WeatherError::Type)?;
            if n.is_finite() && n.abs() >= 2_f64.powi(127) {
                // The door represents integers outside JSON's integer range by their exact digits.
                Ok(Value::String(format!("{n:.0}")))
            } else {
                Ok(num::int_value(num::round(n)?))
            }
        }
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct ChartHour {
    pub time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rain_chance: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<Value>,
}

pub fn by_hour(data: &Value) -> Result<Vec<ChartHour>> {
    if !mapping(data) {
        return Err(WeatherError::Type);
    }
    let hourly = field(data, "hourly").ok_or(WeatherError::Key)?;
    let current = field(data, "current").ok_or(WeatherError::Key)?;
    if !mapping(current) {
        return Err(WeatherError::Type);
    }
    let now = text::slice_chars(&string(field(current, "time").ok_or(WeatherError::Key)?), Some(0), Some(13));
    if !mapping(hourly) {
        return Err(WeatherError::Attribute);
    }
    let temps = field(hourly, "temperature_2m");
    let chances = field(hourly, "precipitation_probability");
    let winds = field(hourly, "wind_speed_10m");
    let units = field(data, "hourly_units").filter(|v| truth(v));
    if units.is_some_and(|v| !mapping(v)) {
        return Err(WeatherError::Attribute);
    }
    let unit = units.and_then(|v| field(v, "wind_speed_10m")).map_or(Cow::Borrowed("m/s"), string);
    let mut out = Vec::new();
    let mut append = |index, stamp: &str| -> Result<()> {
        if text::slice_chars(stamp, Some(0), Some(13)) < now {
            return Ok(());
        }
        let temp = sample(temps, index)?;
        let chance = sample(chances, index)?;
        let wind = sample(winds, index)?;
        out.push(ChartHour {
            time: text::slice_chars(stamp, Some(0), Some(16)),
            temp: temp.as_deref().map(rounded_temp).transpose()?,
            rain_chance: chance.map(Cow::into_owned),
            wind: wind
                .as_deref()
                .map(|v| -> Result<Value> {
                    let n = number(v).ok_or(WeatherError::Type)?;
                    let rounded = num::round_to(wind_to_ms(n, Some(&unit)), 1)?;
                    Ok(Number::from_f64(rounded).map_or_else(|| serde_json::json!({"$float": num::float_str(rounded)}), Value::Number))
                })
                .transpose()?,
        });
        Ok(())
    };
    match field(hourly, "time").filter(|v| truth(v)) {
        Some(Value::Array(stamps)) => {
            for (index, stamp) in stamps.iter().enumerate() {
                append(index, &string(stamp))?;
            }
        }
        Some(Value::String(stamps)) => {
            for (index, stamp) in stamps.chars().enumerate() {
                append(index, stamp.encode_utf8(&mut [0; 4]))?;
            }
        }
        Some(Value::Object(stamps)) => {
            for (index, stamp) in stamps.keys().enumerate() {
                append(index, stamp)?;
            }
        }
        Some(_) => return Err(WeatherError::Type),
        None => {}
    }
    Ok(out)
}

const LABELS: [(&str, &str); 9] = [
    ("clear", "맑음"),
    ("partly_cloudy", "구름 조금"),
    ("cloudy", "흐림"),
    ("fog", "안개"),
    ("drizzle", "이슬비"),
    ("rain", "비"),
    ("heavy_rain", "강한 비"),
    ("snow", "눈"),
    ("thunderstorm", "천둥번개"),
];
const KNOWN_PLACE: f64 = 0.35; // OpenStreetMap's importance: towns are above it, shops and streets below
const WEEKDAY_LETTERS: [&str; 7] = ["월", "화", "수", "목", "금", "토", "일"];

pub fn air_url(lat: Coordinate, lon: Coordinate) -> String {
    format!("https://air-quality-api.open-meteo.com/v1/air-quality?latitude={lat}&longitude={lon}&current=pm10,pm2_5&timezone=auto")
}

pub fn search_url(name: &str) -> String {
    format!(
        "https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit=1&accept-language=ko&layer=address",
        text::quote_plus(name)
    )
}

fn label_of(condition: &str) -> Result<&'static str> {
    LABELS.iter().find(|(name, _)| *name == condition).map(|(_, label)| *label).ok_or(WeatherError::Key)
}

/// Python's `int()`.
fn int_of(value: &Value) -> Result<i128> {
    match value {
        Value::Bool(b) => Ok(i128::from(*b)),
        Value::Number(n) => {
            if let Some(n) = n.as_i64() {
                return Ok(i128::from(n));
            }
            let n = n.as_f64().ok_or(WeatherError::Type)?;
            if n.is_infinite() {
                return Err(WeatherError::Overflow);
            }
            Ok(num::round(n.trunc())?)
        }
        Value::String(s) => Ok(num::int_of(s)?),
        Value::Null | Value::Array(_) | Value::Object(_) => Err(WeatherError::Type),
    }
}

/// Python's `float()`, with the error it would raise.
pub(crate) fn float_of(value: &Value) -> Result<f64> {
    match value {
        Value::String(s) => Ok(num::float_of(s)?),
        _ => number(value).ok_or(WeatherError::Type),
    }
}

/// Python's `max` of numbers: the first of them unless a later one is greater.
fn greatest(numbers: impl Iterator<Item = f64>) -> Option<f64> {
    numbers.reduce(|best, n| if n > best { n } else { best })
}

/// The order in which CPython walks a `set` of these whole numbers: it decides which of two equally frequent sky codes names a day.
fn set_order(numbers: &[i128]) -> Vec<i128> {
    fn hash(n: i128) -> u64 {
        const MODULUS: i128 = (1 << 61) - 1;
        let reduced = n.unsigned_abs().checked_rem(MODULUS.unsigned_abs()).unwrap_or(0);
        let hashed = u64::try_from(reduced).unwrap_or(0);
        if n >= 0 {
            hashed
        } else if hashed == 1 {
            u64::MAX - 1
        } else {
            hashed.wrapping_neg()
        }
    }
    fn place(table: &mut [Option<i128>], n: i128) -> bool {
        let mask = table.len().saturating_sub(1);
        let mut perturb = hash(n);
        let mut at = usize::try_from(perturb & u64::try_from(mask).unwrap_or(0)).unwrap_or(0);
        loop {
            // CPython looks at the slot and up to nine after it before it jumps.
            let probes = if at.saturating_add(9) <= mask { 10 } else { 1 };
            for slot in table.iter_mut().skip(at).take(probes) {
                match slot {
                    None => {
                        *slot = Some(n);
                        return true;
                    }
                    Some(there) if *there == n => return false,
                    Some(_) => {}
                }
            }
            perturb >>= 5;
            let next = u64::try_from(at).unwrap_or(0).wrapping_mul(5).wrapping_add(1).wrapping_add(perturb);
            at = usize::try_from(next & u64::try_from(mask).unwrap_or(0)).unwrap_or(0);
        }
    }
    let mut table: Vec<Option<i128>> = vec![None; 8];
    let mut used = 0_usize;
    for &n in numbers {
        if !place(&mut table, n) {
            continue;
        }
        used = used.saturating_add(1);
        if used.saturating_mul(5) < table.len().saturating_sub(1).saturating_mul(3) {
            continue;
        }
        let wanted = used.saturating_mul(if used > 50_000 { 2 } else { 4 });
        let mut size = 8_usize;
        while size <= wanted {
            size = size.saturating_mul(2);
        }
        let old = std::mem::replace(&mut table, vec![None; size]);
        for moved in old.into_iter().flatten() {
            place(&mut table, moved);
        }
    }
    table.into_iter().flatten().collect()
}

/// The most frequent of `walked`, the first in that order among equals.
fn most_often<T: PartialEq + Copy>(walked: &[T], all: &[T]) -> Option<T> {
    let count = |one: T| all.iter().filter(|&&other| other == one).count();
    walked.iter().copied().reduce(|best, one| if count(one) > count(best) { one } else { best })
}

#[derive(Debug, Clone, PartialEq)]
struct HourPoint {
    hour: String,
    temp_c: f64,
    precip_prob: f64,
}

struct Current {
    temp_c: f64,
    feels_c: f64,
    humidity: f64,
    precip_mm: f64,
    wind_ms: f64,
    condition: &'static str,
    is_day: bool,
    hourly: Vec<HourPoint>,
}

fn list<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> &'a [Value] {
    object.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// The weather of the moment and of the next twelve hours, out of the forecast's answer.
fn current(data: &Value) -> Result<Current> {
    let data = data.as_object().ok_or_else(|| WeatherError::Unusable("weather response was not a JSON object".into()))?;
    let (Some(now), Some(hourly)) = (data.get("current").and_then(Value::as_object), data.get("hourly").and_then(Value::as_object)) else {
        return Err(WeatherError::Unusable("weather response missing current or hourly data".into()));
    };
    let no_code = || WeatherError::Unusable("weather response missing weather_code".into());
    let code = match int_of(now.get("weather_code").ok_or_else(no_code)?) {
        Err(WeatherError::Type | WeatherError::Value) => return Err(no_code()),
        other => other?,
    };
    let field = |name: &str| as_float(now.get(name).unwrap_or(&Value::Null), name);
    let temp_c = field("temperature_2m")?;
    let feels_c = field("apparent_temperature")?;
    let humidity = field("relative_humidity_2m")?;
    let precip_mm = now.get("precipitation").map_or(Ok(0.0), |v| as_float(v, "precipitation"))?;
    let unit =
        data.get("current_units").and_then(Value::as_object).and_then(|u| u.get("wind_speed_10m")).map_or(Cow::Borrowed("m/s"), string);
    let wind = now.get("wind_speed_10m").map_or(Ok(0.0), |v| as_float(v, "wind_speed_10m"))?;
    let wind_ms = wind_to_ms(wind, Some(&unit));
    let is_day = now.get("is_day").map_or(Ok(1), int_of)? != 0;

    let times = list(hourly, "time");
    let temps = list(hourly, "temperature_2m");
    let chances = list(hourly, "precipitation_probability");
    let stamp = now.get("time").filter(|v| truth(v)).map_or(Cow::Borrowed(""), string);
    let key = text::slice_chars(&stamp, Some(0), Some(13));
    let start = if key.is_empty() {
        0
    } else {
        times.iter().position(|entry| text::slice_chars(&string(entry), Some(0), Some(13)) == key).unwrap_or(0)
    };
    let mut points = Vec::with_capacity(12);
    for (index, time) in times.iter().enumerate().skip(start).take(12) {
        let cell =
            |row: &[Value], instead: f64, name: &str| row.get(index).filter(|v| !v.is_null()).map_or(Ok(instead), |v| as_float(v, name));
        points.push(HourPoint {
            hour: hour_label(&string(time)),
            temp_c: cell(temps, temp_c, "hourly temperature")?,
            precip_prob: cell(chances, 0.0, "hourly precipitation probability")?,
        });
    }
    let condition = condition_from_code(&num::int_value(code))?;
    Ok(Current { temp_c, feels_c, humidity, precip_mm, wind_ms, condition, is_day, hourly: points })
}

struct Day {
    date: Date,
    temp_max: f64,
    temp_min: f64,
    precip_max: f64,
    peak_hour: i64,
    condition: &'static str,
    label_ko: String,
}

/// The hour a label of the form `%02d시` names.
fn hour_of(label: &str) -> Result<i64> {
    let mut chars = label.chars();
    chars.next_back();
    i64::try_from(num::int_of(chars.as_str())?).map_err(|_why| WeatherError::Overflow)
}

/// One day of the hourly forecast. Rain before the hour `since` is over.
fn day_of(data: &Value, date: Date, since: i64) -> Result<Day> {
    let hourly = data
        .as_object()
        .and_then(|d| d.get("hourly"))
        .and_then(Value::as_object)
        .ok_or_else(|| WeatherError::Unusable("weather response missing hourly data".into()))?;
    let target = date.isoformat();
    let times = list(hourly, "time");
    let rows: Vec<(usize, Cow<'_, str>)> = times
        .iter()
        .enumerate()
        .map(|(i, stamp)| (i, string(stamp)))
        .filter(|(_, stamp)| text::slice_chars(stamp, Some(0), Some(10)) == target)
        .collect();
    if rows.is_empty() {
        return Err(WeatherError::Unusable(format!("no forecast for {target}")));
    }
    let (temps, chances, codes) = (hourly.get("temperature_2m"), hourly.get("precipitation_probability"), hourly.get("weather_code"));
    let (mut points, mut day_codes, mut hours) = (Vec::with_capacity(rows.len()), Vec::new(), Vec::new());
    for (index, stamp) in &rows {
        let hour = num::int_of(&text::slice_chars(stamp, Some(11), Some(13)))?;
        let cell = |row: Option<&Value>, name: &str| sample(row, *index)?.map_or(Ok(0.0), |v| as_float(&v, name));
        let point = HourPoint {
            hour: format!("{hour:02}시"),
            temp_c: cell(temps, "hourly temperature")?,
            precip_prob: cell(chances, "hourly precipitation probability")?,
        };
        if let Some(code) = sample(codes, *index)? {
            day_codes.push(int_of(&code)?);
            hours.push((hour_of(&point.hour)?, condition_from_code(&code)?, point.precip_prob));
        }
        points.push(point);
    }
    let mut peak: Option<&HourPoint> = None;
    for point in &points {
        if hour_of(&point.hour)? >= since && peak.is_none_or(|best| point.precip_prob > best.precip_prob) {
            peak = Some(point);
        }
    }
    let peak = peak.or(points.last()).ok_or(WeatherError::Index)?;
    let code = most_often(&set_order(&day_codes), &day_codes).unwrap_or(0);
    let mut condition = condition_from_code(&num::int_value(code))?;
    let mut sky = label_of(condition)?.to_owned();
    let later: Vec<Value> = hours
        .iter()
        .filter(|hour| hour.0 >= since)
        .map(|(hour, condition, chance)| {
            let chance = Number::from_f64(*chance).map_or_else(|| serde_json::json!({"$float": num::float_str(*chance)}), Value::Number);
            serde_json::json!([hour, condition, chance])
        })
        .collect();
    let falls = falls(&later)?;
    if let Some(heaviest) = falls.iter().filter_map(|(c, _, _)| FALLS.iter().position(|f| f == c)).max() {
        let mut spans = Vec::with_capacity(falls.len());
        for (c, a, z) in &falls {
            let (a, z) = (int_of(a)?, int_of(z)?);
            let from = hour_ko(i64::try_from(a).map_err(|_why| WeatherError::Overflow)?);
            let until = if z > a {
                format!("부터 {}까지", hour_ko(i64::try_from(z).map_err(|_why| WeatherError::Overflow)?))
            } else {
                "쯤".to_owned()
            };
            spans.push(format!("{from}{until} {}", label_of(c)?));
        }
        sky = spans.join(", ");
        // Most hours of a day are dry, and still it is no clear day.
        let dry: Vec<&str> = hours.iter().map(|hour| hour.1).filter(|c| !FALLS.contains(c)).collect();
        if let Some(usual) = most_often(&dry, &dry) {
            sky.push_str(", 그 밖에는 ");
            sky.push_str(label_of(usual)?);
        }
        condition = FALLS.get(heaviest).copied().ok_or(WeatherError::Index)?;
    }
    Ok(Day {
        date,
        temp_max: greatest(points.iter().map(|p| p.temp_c)).ok_or(WeatherError::Value)?,
        temp_min: points.iter().map(|p| p.temp_c).reduce(|best, n| if n < best { n } else { best }).ok_or(WeatherError::Value)?,
        precip_max: peak.precip_prob,
        peak_hour: hour_of(&peak.hour)?,
        condition,
        label_ko: sky,
    })
}

#[derive(Debug, Serialize)]
pub struct Now {
    pub sky: &'static str,
    pub condition: &'static str,
    pub temp: i128,
    pub feels: i128,
    pub humidity: i128,
    pub wind_ms: f64,
    pub rain_mm: f64,
    pub is_day: bool,
}

#[derive(Debug, Serialize)]
pub struct NextHour {
    pub time: String,
    pub temp: i128,
    pub rain_chance: i128,
}

#[derive(Debug, Serialize)]
pub struct DayFacts {
    pub day: String,
    pub date: String,
    pub weekday: String,
    pub sky: String,
    pub condition: &'static str,
    pub high: i128,
    pub low: i128,
    pub rain_chance: i128,
    pub rain_peak: String,
}

/// Everything known about the weather at a place, as one set of facts for screen and voice.
#[derive(Debug, Serialize)]
pub struct Facts {
    pub place: String,
    pub now: Now,
    pub next_hours: Vec<NextHour>,
    pub days: Vec<DayFacts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air: Option<Value>,
    pub by_hour: Vec<ChartHour>,
    pub source: &'static str,
}

/// The facts of `look`, out of the forecast's answer (with the dust under `air`, when it came in time) and the name of the place.
pub fn facts(data: &Value, place: &str) -> Result<Facts> {
    static PROVINCE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("(?:특별자치|광역|특별)[시도]").ok());
    let now = current(data)?;
    let stamp = string(data.get("current").and_then(|c| c.get("time")).ok_or(WeatherError::Key)?);
    let first = Date::fromisoformat(&text::slice_chars(&stamp, Some(0), Some(10))).map_err(|_why| WeatherError::Value)?;
    let mut days = Vec::with_capacity(7);
    for offset in 0..7_u8 {
        let since = if offset == 0 { num::int_of(&text::slice_chars(&stamp, Some(11), Some(13)))? } else { 0 };
        let since = i64::try_from(since).map_err(|_why| WeatherError::Overflow)?;
        let date = first.add_days(i64::from(offset)).map_err(|_why| WeatherError::Overflow)?;
        let day = match day_of(data, date, since) {
            // The forecast ends here.
            Err(WeatherError::Unusable(_) | WeatherError::InvalidField(_)) => break,
            day => day?,
        };
        let name = day.date.isoformat();
        let weekday = usize::try_from(day.date.weekday()).ok().and_then(|at| WEEKDAY_LETTERS.get(at)).ok_or(WeatherError::Index)?;
        let label = match offset {
            0 => "오늘".to_owned(),
            1 => "내일".to_owned(),
            2 => "모레".to_owned(),
            3 => "글피".to_owned(),
            _ => format!("{}/{} ({weekday})", text::slice_chars(&name, Some(5), Some(7)), text::slice_chars(&name, Some(8), Some(10))),
        };
        days.push(DayFacts {
            day: label,
            weekday: format!("{weekday}요일"),
            date: name,
            sky: day.label_ko,
            condition: day.condition,
            high: num::round(day.temp_max)?,
            low: num::round(day.temp_min)?,
            rain_chance: num::round(day.precip_max)?,
            rain_peak: hour_ko(day.peak_hour),
        });
    }
    let place = match PROVINCE.as_ref() {
        Some(province) => province.replace_all(place, "").into_owned(),
        None => place.to_owned(),
    };
    let sky = Now {
        sky: label_of(now.condition)?,
        condition: now.condition,
        temp: num::round(now.temp_c)?,
        feels: num::round(now.feels_c)?,
        humidity: num::round(now.humidity)?,
        wind_ms: num::round_to(now.wind_ms, 1)?,
        rain_mm: now.precip_mm,
        is_day: now.is_day,
    };
    let next_hours = now
        .hourly
        .iter()
        .map(|p| Ok(NextHour { time: hour_ko(hour_of(&p.hour)?), temp: num::round(p.temp_c)?, rain_chance: num::round(p.precip_prob)? }))
        .collect::<Result<_>>()?;
    Ok(Facts { place, now: sky, next_hours, days, air: data.get("air").cloned(), by_hour: by_hour(data)?, source: "Open-Meteo" })
}

/// Fine dust now, graded as the Korean environment ministry does; `None` when the answer does not tell it.
pub fn dust(answer: &Value) -> Option<Value> {
    let now = answer.get("current")?.as_object()?;
    let (pm10, pm2_5) = (number(now.get("pm10")?)?, number(now.get("pm2_5")?)?);
    let above = |value: f64, limits: [f64; 3]| limits.iter().filter(|&&limit| value > limit).count();
    let level = above(pm10, [30.0, 80.0, 150.0]).max(above(pm2_5, [15.0, 35.0, 75.0]));
    let grade = ["좋음", "보통", "나쁨", "매우 나쁨"].get(level)?;
    Some(
        serde_json::json!({"pm10": num::int_value(num::round(pm10).ok()?), "pm2_5": num::int_value(num::round(pm2_5).ok()?), "grade": grade}),
    )
}

/// The town of a reverse look-up, with its district.
pub fn town(data: &Value) -> Option<String> {
    let data = data.as_object()?;
    if let Some(address) = data.get("address").and_then(Value::as_object) {
        let first = |keys: &[&str]| {
            keys.iter().filter_map(|key| address.get(*key)?.as_str()).map(text::strip).find(|value| !value.is_empty()).unwrap_or("")
        };
        let primary = first(&["city", "town", "village", "municipality", "county", "state"]);
        let secondary = first(&["city_district", "borough", "district", "suburb"]);
        let mut parts = Vec::with_capacity(2);
        if !primary.is_empty() {
            parts.push(primary);
        }
        if !secondary.is_empty() && secondary != primary && !primary.contains(secondary) {
            parts.push(secondary);
        }
        if !parts.is_empty() {
            return Some(parts.join(" "));
        }
    }
    let display = data.get("display_name")?.as_str()?;
    let head = text::strip(display.split(',').next().unwrap_or(""));
    (!head.is_empty()).then(|| head.to_owned())
}

/// Where a town the boss named is.
#[derive(Debug, PartialEq, Serialize)]
pub struct Town {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
}

/// The first hit of a search for `name`, when it is a town; `None` when the word is no town ("바깥", "회사").
pub fn found_town(found: &Value, name: &str) -> Result<Option<Town>> {
    if !truth(found) {
        return Ok(None);
    }
    let first = match found {
        Value::Array(hits) => hits.first().ok_or(WeatherError::Index)?,
        Value::Object(_) => return Err(WeatherError::Key),
        Value::String(_) => return Err(WeatherError::Attribute),
        Value::Null | Value::Bool(_) | Value::Number(_) => return Err(WeatherError::Type),
    };
    let first = first.as_object().ok_or(WeatherError::Attribute)?;
    let importance = first.get("importance").filter(|v| truth(v)).map_or(Ok(0.0), float_of)?;
    if importance >= KNOWN_PLACE {
        let coordinate = |key| float_of(first.get(key).ok_or(WeatherError::Key)?);
        return Ok(Some(Town { lat: coordinate("lat")?, lon: coordinate("lon")?, name: name.to_owned() }));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn falls_crosses_one_dry_hour_but_splits_at_a_longer_gap() -> Result<()> {
        let hours = [json!([10, "rain", 50.0]), json!([11, "clear", 80.0]), json!([12, "snow", 10.0]), json!([15, "thunderstorm", 29.0])];
        assert_eq!(falls(&hours)?, vec![("snow", &json!(10), &json!(12))]);
        Ok(())
    }

    #[test]
    fn reverse_url_encodes_positive_exponent() {
        assert_eq!(
            reverse_url(Coordinate::Float(1e16), Coordinate::Integer(-2)),
            "https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat=1e%2B16&lon=-2&accept-language=ko&zoom=10"
        );
    }
}
