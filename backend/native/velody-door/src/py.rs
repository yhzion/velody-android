use crate::args::{Answer, Args, NotAsked};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use velody_logic::py::date::{self, Date, DateError, DateTime, Offset};
use velody_logic::py::diff;
use velody_logic::py::num::{self, NumError};
use velody_logic::py::re::{Flags, Match, Re};
use velody_logic::py::text::{self, TextError};

type Cache = HashMap<(String, String), Option<Arc<Re>>>;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn compiled(args: &Args) -> Result<Arc<Re>, NotAsked> {
    let pattern = args.text(0, "pattern")?;
    let flags_text = args.text(1, "flags").unwrap_or_default();
    let key = (pattern.clone(), flags_text.clone());
    if let Some(hit) = CACHE.lock().ok().and_then(|m| m.get(&key).cloned()) {
        return hit.ok_or_else(|| NotAsked(format!("bad pattern: {pattern}")));
    }
    let flags = Flags::from_letters(&flags_text).unwrap_or(Flags::EMPTY);
    let made = Re::new(&pattern, flags).map(Arc::new).ok();
    if let Ok(mut m) = CACHE.lock() {
        m.insert(key, made.clone());
    }
    made.ok_or_else(|| NotAsked(format!("bad pattern: {pattern}")))
}

fn spans(m: &Match<'_>) -> Value {
    let mut out = Vec::new();
    for n in 0..=m.groups() {
        out.push(match m.span(n) {
            Some((s, e)) => json!([s, e]),
            None => Value::Null,
        });
    }
    Value::Array(out)
}

fn got(v: Value) -> Answer {
    Answer::Got(v)
}
fn float_got(x: f64) -> Answer {
    got(json!({"$float": num::float_str(x)}))
}
fn num_err(e: NumError) -> Answer {
    match e {
        NumError::Value => Answer::Raises("ValueError"),
        NumError::Overflow => Answer::Raises("OverflowError"),
    }
}
fn text_err(_e: TextError) -> Answer {
    Answer::Raises("ValueError")
}

fn decode(v: &Value) -> Value {
    if let Value::Object(map) = v
        && map.len() == 1
    {
        if let Some(Value::String(s)) = map.get("$float") {
            if let Ok(f) = s.parse::<f64>()
                && let Some(n) = serde_json::Number::from_f64(f)
            {
                return Value::Number(n);
            }
            return Value::String(s.clone());
        }
        if let Some(Value::Array(pairs)) = map.get("$dict") {
            let mut obj = serde_json::Map::new();
            for pair in pairs {
                if let Some(arr) = pair.as_array()
                    && let (Some(k), Some(val)) = (arr.first().and_then(Value::as_str), arr.get(1))
                {
                    obj.insert(k.to_owned(), decode(val));
                }
            }
            return Value::Object(obj);
        }
    }
    match v {
        Value::Array(items) => Value::Array(items.iter().map(decode).collect()),
        _ => v.clone(),
    }
}

fn opt_int(args: &Args, place: usize, name: &str) -> Result<Option<i64>, NotAsked> {
    match args.arg(place, name, None) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|v| i64::try_from(v).ok()))
            .map(Some)
            .ok_or_else(|| NotAsked(format!("{name} is not an integer"))),
        Some(other) => Err(NotAsked(format!("{name} is not an integer: {other}"))),
    }
}

fn date_answer<T: serde::Serialize>(result: Result<T, DateError>) -> Answer {
    match result {
        Ok(value) => got(json!(value)),
        Err(error) => Answer::Raises(error.py_exception()),
    }
}

fn date_call(name: &str, args: &Args) -> Result<Answer, NotAsked> {
    let text = || args.read::<String>(0, "text", None);
    let day = || args.read::<Date>(0, "date", None);
    let at = || args.read::<DateTime>(0, "datetime", None);
    Ok(match name {
        "date_fromisoformat" => date_answer(Date::fromisoformat(&text()?)),
        "date_datetime_fromisoformat" => date_answer(DateTime::fromisoformat(&text()?)),
        "date_weekday" => got(json!(day()?.weekday())),
        "date_days_since" => got(json!(day()?.days_since(args.read(1, "other", None)?))),
        "date_add_days" => date_answer(day()?.add_days(args.read(1, "days", None)?)),
        "date_add_minutes" => date_answer(at()?.add_minutes(args.read(1, "minutes", None)?)),
        "date_strftime" => date_answer(day()?.strftime(&args.read::<String>(1, "format", None)?)),
        "date_datetime_strftime" => date_answer(at()?.strftime(&args.read::<String>(1, "format", None)?)),
        "date_local_strftime" => date_answer(date::strftime_system(&args.read::<String>(1, "format", None)?, args.number(0, "timestamp")?)),
        "date_timestamp" => date_answer(at()?.with_fold(args.read(1, "fold", Some(false))?).timestamp()),
        "date_fromtimestamp" => {
            let timestamp = args.number(0, "timestamp")?;
            let offset: Option<i64> = args.read(1, "offset", Some(None))?;
            let dt = match offset {
                Some(offset) => Offset::from_microseconds(offset).and_then(|offset| DateTime::from_timestamp_offset(timestamp, offset)),
                None => DateTime::from_timestamp(timestamp),
            };
            date_answer(dt.and_then(|dt| Ok((dt, dt.fold(), dt.timestamp()?))))
        }
        _ => return Err(NotAsked(format!("unknown py date function {name}"))),
    })
}

// An integer argument to round(x, n) is never converted to a double in Python.
fn round_integer(x: i128, n: i64) -> i128 {
    if n >= 0 {
        return x;
    }
    if n < -20 {
        return 0;
    }
    let unit = 10_i128.pow((-n) as u32);
    let (whole, rest) = (x / unit, (x % unit).abs());
    if rest * 2 > unit || (rest * 2 == unit && whole % 2 != 0) { (whole + x.signum()) * unit } else { whole * unit }
}

/// One compact result per scalar, so the full Unicode range fits in small batches.
fn character(c: char) -> u32 {
    let mut buf = [0; 4];
    let s = c.encode_utf8(&mut buf);
    let flags = [
        text::isalpha(s),
        text::isalnum(s),
        text::isdecimal(s),
        text::isdigit_all(s),
        text::isspace(s),
        text::isprintable(s),
        text::isascii(s),
    ];
    flags.into_iter().fold(text::decimal_digit(c).map_or(0, |n| n + 1), |bits, b| (bits << 1) | u32::from(b))
}

pub(crate) fn call(name: &str, args: &Args) -> Answer {
    if name == "split" && args.positional.len() < 3 {
        return match args.text(0, "text") {
            Ok(text) => Answer::Got(Value::Array(text::split(&text).into_iter().map(str::to_owned).map(Value::String).collect())),
            Err(e) => Answer::NotAsked(e.0),
        };
    }
    let ok = |r: Result<Answer, NotAsked>| r.unwrap_or_else(|e| Answer::NotAsked(e.0));
    if name.starts_with("date_") {
        return ok(date_call(name, args));
    }
    match name {
        "character" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Array(text.chars().map(character).map(Value::from).collect())))
        })()),
        "finditer" => ok((|| {
            let re = compiled(args)?;
            let text = args.text(2, "text")?;
            let matches = re.finditer(&text).map_err(|e| NotAsked(e.to_string()))?;
            Ok(got(Value::Array(matches.iter().map(spans).collect())))
        })()),
        "match" | "fullmatch" | "search" => ok((|| {
            let re = compiled(args)?;
            let text = args.text(2, "text")?;
            let m = match name {
                "match" => re.match_(&text),
                "fullmatch" => re.fullmatch(&text),
                _ => re.search(&text),
            }
            .map_err(|e| NotAsked(e.to_string()))?;
            Ok(got(m.map_or(Value::Null, |m| spans(&m))))
        })()),
        "sub" => ok((|| {
            let re = compiled(args)?;
            let text = args.text(2, "text")?;
            let out = re.sub("<>", &text).map_err(|e| NotAsked(e.to_string()))?;
            Ok(got(Value::String(out)))
        })()),
        "split" => ok((|| {
            let re = compiled(args)?;
            let text = args.text(2, "text")?;
            let parts = re.split(&text).map_err(|e| NotAsked(e.to_string()))?;
            Ok(got(Value::Array(parts.into_iter().map(|p| p.map_or(Value::Null, Value::String)).collect())))
        })()),
        "strip" | "lstrip" | "rstrip" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(match name {
                "strip" => text::strip(&text).to_owned(),
                "lstrip" => text::lstrip(&text).to_owned(),
                _ => text::rstrip(&text).to_owned(),
            })))
        })()),
        "strip_of" | "lstrip_of" | "rstrip_of" => ok((|| {
            let text = args.text(0, "text")?;
            let chars = args.text(1, "chars")?;
            Ok(got(Value::String(match name {
                "strip_of" => text::strip_of(&text, &chars).to_owned(),
                "lstrip_of" => text::lstrip_of(&text, &chars).to_owned(),
                _ => text::rstrip_of(&text, &chars).to_owned(),
            })))
        })()),
        "splitlines" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Array(text::splitlines(&text).into_iter().map(Value::String).collect())))
        })()),
        "split_on" | "rsplit_on" => ok((|| {
            let text = args.text(0, "text")?;
            let sep = args.text(1, "sep")?;
            let maxsplit = args.integer(2, "maxsplit", Some(-1))?;
            let parts = if name == "split_on" { text::split_on(&text, &sep, maxsplit) } else { text::rsplit_on(&text, &sep, maxsplit) };
            match parts {
                Ok(parts) => Ok(got(Value::Array(parts.into_iter().map(Value::String).collect()))),
                Err(e) => Ok(text_err(e)),
            }
        })()),
        "lower" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(text::lower(&text))))
        })()),
        "upper" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(text::upper(&text))))
        })()),
        "casefold" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(text::casefold(&text))))
        })()),
        "isdigit" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Bool(text::isdigit_all(&text))))
        })()),
        "isdecimal" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Bool(text::isdecimal(&text))))
        })()),
        "isascii" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Bool(text::isascii(&text))))
        })()),
        "isspace" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Bool(text::isspace(&text))))
        })()),
        "isalpha" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Bool(text::isalpha(&text))))
        })()),
        "isalnum" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Bool(text::isalnum(&text))))
        })()),
        "isprintable" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::Bool(text::isprintable(&text))))
        })()),
        "partition" | "rpartition" => ok((|| {
            let text = args.text(0, "text")?;
            let sep = args.text(1, "sep")?;
            let parts = if name == "partition" { text::partition(&text, &sep) } else { text::rpartition(&text, &sep) };
            match parts {
                Ok((a, b, c)) => Ok(got(json!([a, b, c]))),
                Err(e) => Ok(text_err(e)),
            }
        })()),
        "slice" => ok((|| {
            let text = args.text(0, "text")?;
            let a = opt_int(args, 1, "start")?;
            let b = opt_int(args, 2, "stop")?;
            Ok(got(Value::String(text::slice_chars(&text, a, b))))
        })()),
        "find" => ok((|| {
            let text = args.text(0, "text")?;
            let sub = args.text(1, "sub")?;
            Ok(got(json!(text::find(&text, &sub))))
        })()),
        "rfind" => ok((|| {
            let text = args.text(0, "text")?;
            let sub = args.text(1, "sub")?;
            Ok(got(json!(text::rfind(&text, &sub))))
        })()),
        "count" => ok((|| {
            let text = args.text(0, "text")?;
            let sub = args.text(1, "sub")?;
            Ok(got(json!(text::count(&text, &sub))))
        })()),
        "normalize" => ok((|| {
            let form = args.text(0, "form")?;
            let text = args.text(1, "text")?;
            match text::normalize(&form, &text) {
                Ok(out) => Ok(got(Value::String(out))),
                Err(e) => Ok(text_err(e)),
            }
        })()),
        "len" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(json!(text::len_chars(&text))))
        })()),
        "round" => ok((|| match num::round(args.number(0, "x")?) {
            Ok(v) => Ok(got(num::int_value(v))),
            Err(e) => Ok(num_err(e)),
        })()),
        "round_to" => ok((|| {
            let n = args.integer(1, "ndigits", Some(0))?;
            if let Some(Value::Number(num)) = args.arg(0, "x", None)
                && let Some(i) = num.as_i64().map(i128::from).or_else(|| num.as_u64().map(i128::from))
            {
                return Ok(got(num::int_value(round_integer(i, n))));
            }
            let x = args.number(0, "x")?;
            match num::round_to(x, n) {
                Ok(v) => Ok(float_got(v)),
                Err(e) => Ok(num_err(e)),
            }
        })()),
        "fixed" => ok((|| {
            let x = args.number(0, "x")?;
            let n = args.integer(1, "n", Some(0))? as usize;
            Ok(got(Value::String(num::fixed(x, n))))
        })()),
        "general" => ok((|| {
            let x = args.number(0, "x")?;
            let n = args.integer(1, "n", Some(1))? as usize;
            Ok(got(Value::String(num::general(x, n))))
        })()),
        "percent" => ok((|| {
            let x = args.number(0, "x")?;
            let n = args.integer(1, "n", Some(0))? as usize;
            Ok(got(Value::String(num::percent(x, n))))
        })()),
        "comma" => ok((|| {
            let n = args.integer(0, "n", None)?;
            Ok(got(Value::String(num::comma(n))))
        })()),
        "comma_general" => ok((|| {
            let x = args.number(0, "x")?;
            let n = args.integer(1, "n", Some(1))? as usize;
            Ok(got(Value::String(num::comma_general(x, n))))
        })()),
        "float_str" => ok((|| {
            // Python's str() differs for int and float arguments.
            if let Some(Value::Number(n)) = args.arg(0, "x", None) {
                if let Some(i) = n.as_i64() {
                    return Ok(got(Value::String(i.to_string())));
                }
                if let Some(u) = n.as_u64() {
                    return Ok(got(Value::String(u.to_string())));
                }
            }
            let x = args.number(0, "x")?;
            Ok(got(Value::String(num::float_str(x))))
        })()),
        "int_of" => ok((|| match num::int_of(&args.text(0, "text")?) {
            Ok(v) => Ok(got(num::int_value(v))),
            Err(e) => Ok(num_err(e)),
        })()),
        "float_of" => ok((|| match num::float_of(&args.text(0, "text")?) {
            Ok(v) => Ok(float_got(v)),
            Err(e) => Ok(num_err(e)),
        })()),
        "repr" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(text::repr_str(&text))))
        })()),
        "json" | "json_ascii" | "json_compact" | "json_sorted" => ok((|| {
            let raw = args.arg(0, "value", None).ok_or_else(|| NotAsked("missing value".to_owned()))?;
            let v = decode(raw);
            let out = match name {
                "json" => num::json_dumps(&v, false, false, false),
                "json_ascii" => num::json_dumps(&v, true, false, false),
                "json_compact" => num::json_dumps(&v, false, true, false),
                _ => num::json_dumps(&v, false, false, true),
            };
            Ok(got(Value::String(out)))
        })()),
        "html_escape" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(text::html_escape(&text))))
        })()),
        "html_unescape" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(text::html_unescape(&text))))
        })()),
        "shell_quote" => ok((|| {
            let text = args.text(0, "text")?;
            Ok(got(Value::String(text::shell_quote(&text))))
        })()),
        "blocks" => ok((|| {
            let a: Vec<char> = args.text(0, "a")?.chars().collect();
            let b: Vec<char> = args.text(1, "b")?.chars().collect();
            let matcher = diff::Matcher::new(&a, &b, args.read(2, "autojunk", Some(true))?);
            Ok(got(Value::Array(matcher.blocks().iter().map(|b| json!([b.a, b.b, b.size])).collect())))
        })()),
        "ratio" => ok((|| {
            let a = args.text(0, "a")?;
            let b = args.text(1, "b")?;
            let autojunk = args.read(2, "autojunk", Some(true))?;
            Ok(float_got(diff::ratio(&a, &b, autojunk)))
        })()),
        other => Answer::NotAsked(format!("unknown py call: {other}")),
    }
}
