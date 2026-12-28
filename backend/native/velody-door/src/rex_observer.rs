use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::Value;
use velody_logic::py::{num, value};
use velody_logic::rex_observer;

fn arg<'a>(args: &'a Args, i: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(i, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

/// `text or ""` for a `str` argument: a falsy value is `""`, a truthy
/// non-string is no argument a typed caller can give.
fn or_text(args: &Args, i: usize, name: &str) -> Result<String, NotAsked> {
    match arg(args, i, name)? {
        Value::String(text) => Ok(text.clone()),
        other if !value::truthy(other) => Ok(String::new()),
        other => Err(NotAsked(format!("{name} is not a string: {other}"))),
    }
}

fn answer_i128(result: std::result::Result<i128, num::NumError>) -> Asked {
    match result {
        Ok(value) => got(num::int_value(value)),
        Err(num::NumError::Value) => Ok(Answer::Raises("ValueError")),
        Err(num::NumError::Overflow) => Ok(Answer::Raises("OverflowError")),
    }
}

fn tagged_float(raw: &Value) -> Option<f64> {
    let Value::Object(map) = raw else { return None };
    if map.len() != 1 {
        return None;
    }
    map.get("$float")?.as_str()?.parse().ok()
}

fn parse_answer(args: &Args, i: usize, name: &str, parse: fn(&Value) -> std::result::Result<i128, num::NumError>) -> Asked {
    let raw = arg(args, i, name)?;
    if let Some(f) = tagged_float(raw) {
        if !f.is_finite() {
            return Ok(Answer::Raises(if f.is_nan() { "ValueError" } else { "OverflowError" }));
        }
        let value = serde_json::Number::from_f64(f).map(Value::Number).ok_or_else(|| NotAsked(format!("{name} is not a number")))?;
        return answer_i128(parse(&value));
    }
    answer_i128(parse(raw))
}
pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_one_line" => got(rex_observer::one_line(arg(args, 0, "text")?)?),
        "_clip" => got(rex_observer::clip(arg(args, 0, "text")?, args.integer(1, "limit", None)?)?),
        "_has_secret" => got(rex_observer::has_secret(&or_text(args, 0, "text")?)?),
        "_safe_text" => got(rex_observer::safe_text(arg(args, 0, "value")?, args.integer(1, "limit", None)?)?),
        "_drop_secret_lines" => got(rex_observer::drop_secret_lines(&or_text(args, 0, "text")?)?),
        "_clean_title" => got(rex_observer::clean_title(&or_text(args, 0, "title")?)?),
        "_safe_name" => got(rex_observer::safe_name(arg(args, 0, "value")?)?),
        "_parse_ts" => parse_answer(args, 0, "value", rex_observer::parse_ts),
        "_parse_ms_ts" => parse_answer(args, 0, "value", rex_observer::parse_ms_ts),
        "_message_text" => got(rex_observer::message_text(&args.json_keys()?.read(0, "message", None)?)),
        "_query_tokens" => got(rex_observer::query_tokens(&or_text(args, 0, "text")?)?),
        "_combine_state" => {
            got(rex_observer::combine_state(&args.text(0, "flow_status")?, &args.text(1, "sheet_state")?, &args.text(2, "program_state")?))
        }
        _ => Err(NotAsked(format!("unknown rex_observer function: {name}"))),
    }
}
