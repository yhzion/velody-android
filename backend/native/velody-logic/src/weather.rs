//! Pure forecasts, chart rows and weather formatting from `backend/weather.py`.

use crate::py::{date::Date, num, text};
use serde::Serialize;
use serde_json::{Number, Value};
use std::borrow::Cow;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeatherError {
    InvalidField(String),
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
            Self::InvalidField(_) => "WeatherError",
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

#[allow(clippy::arithmetic_side_effects, reason = "wind conversion only uses floating point and a nonzero divisor")]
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

#[allow(clippy::arithmetic_side_effects, reason = "float differences cannot panic; integer hours are widened before subtraction")]
fn same_span(hour: &Value, end: &Value) -> Result<bool> {
    let integer = |v: &Value| v.as_i64().map(i128::from).or_else(|| v.as_u64().map(i128::from));
    if let (Some(hour), Some(end)) = (integer(hour), integer(end)) {
        return Ok(hour - end <= 2);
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
