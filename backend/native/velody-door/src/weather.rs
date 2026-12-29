use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::Serialize;
use serde_json::Value;
use velody_logic::py::{date::DateTime, num};
use velody_logic::weather::{self, Coordinate, WeatherError};

const NOON: &str = "2026-10-03T14:05:06.500000";

fn answer(result: Result<impl Serialize, WeatherError>) -> Asked {
    match result {
        Ok(value) => got(value),
        Err(error) => Ok(Answer::Raises(error.name())),
    }
}

fn float_answer(value: f64) -> Asked {
    if value.is_finite() { got(value) } else { got(serde_json::json!({"$float": num::float_str(value)})) }
}

fn arg<'a>(args: &'a Args, i: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(i, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

fn false_value(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        Value::Bool(true) => false,
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let coordinate = |i, key| {
        let value = arg(args, i, key)?;
        if let Some(n) = value.as_i64().map(i128::from).or_else(|| value.as_u64().map(i128::from)) {
            Ok(Coordinate::Integer(n))
        } else {
            args.number(i, key).map(Coordinate::Float)
        }
    };
    match name {
        "condition_from_code" => answer(weather::condition_from_code(arg(args, 0, "code")?)),
        "_forecast_url" => got(weather::forecast_url(coordinate(0, "lat")?, coordinate(1, "lon")?)),
        "_reverse_url" => got(weather::reverse_url(coordinate(0, "lat")?, coordinate(1, "lon")?)),
        "_as_float" => {
            let name = args.text(1, "name")?;
            match weather::as_float(arg(args, 0, "value")?, &name) {
                Ok(value) => float_answer(value),
                Err(error) => Ok(Answer::Says(error.name(), error.to_string())),
            }
        }
        "_wind_to_ms" => {
            let unit = arg(args, 1, "unit")?;
            if !unit.is_string() && !false_value(unit) {
                return Ok(Answer::Raises("AttributeError"));
            }
            float_answer(weather::wind_to_ms(args.number(0, "value")?, unit.as_str()))
        }
        "_hour_label" => got(weather::hour_label(&args.text(0, "stamp")?)),
        "day_offsets" => {
            let when = arg(args, 0, "when")?;
            if !when.is_string() && !false_value(when) {
                return Ok(Answer::Raises("AttributeError"));
            }
            let today = if args.arg(1, "today", None).is_some() {
                args.read(1, "today", None)?
            } else {
                let now = if args.now.is_empty() { NOON } else { &args.now };
                DateTime::fromisoformat(now).map_err(|err| NotAsked(format!("now: {err}")))?.date()
            };
            got(weather::day_offsets(when.as_str(), today))
        }
        "_falls" => match arg(args, 0, "hours")?.as_array() {
            Some(hours) => answer(weather::falls(hours)),
            None => Ok(Answer::Raises("TypeError")),
        },
        "by_hour" => answer(weather::by_hour(arg(args, 0, "data")?)),
        _ => Err(NotAsked(format!("unknown weather function: {name}"))),
    }
}
