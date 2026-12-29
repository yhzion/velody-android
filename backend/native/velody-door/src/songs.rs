use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Serialize;
use serde_json::{Map, Value};
use velody_logic::songs;

fn answered<T: Serialize>(result: Result<T, songs::Fault>) -> Asked {
    match result {
        Ok(of) => got(of),
        Err(wrong) => raised(wrong),
    }
}

fn raised(wrong: songs::Fault) -> Asked {
    match wrong {
        songs::Fault::Key => Ok(Answer::Raises("KeyError")),
        songs::Fault::Memory => Ok(Answer::Raises("MemoryError")),
        // a value no typed caller could give
        songs::Fault::Type => Err(NotAsked("a value no typed caller could give".to_owned())),
    }
}

/// The words of a call: a list of lines, or a `Lyrics` object, which is a list that knows more.
fn words(args: &Args, place: usize, name: &str) -> Result<Vec<Value>, NotAsked> {
    let value = args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?;
    let lines = match value {
        Value::Array(lines) => Some(lines),
        Value::Object(map) => map.get("lines").and_then(Value::as_array),
        _ => None,
    };
    let lines = lines.ok_or_else(|| NotAsked(format!("{name} is no list of lines")))?;
    // a mapping with a key that is no string does not come here as one, and no line of the product is one
    if lines.iter().all(Value::is_object) { Ok(lines.clone()) } else { Err(NotAsked(format!("{name} holds what is no line"))) }
}

/// Words, what speaks for them, and what the ear said to them.
type Unsure = (Vec<Value>, Map<String, Value>, Map<String, Value>);

fn unsure(args: &Args) -> Result<Vec<Unsure>, NotAsked> {
    let Some(Value::Array(pairs)) = args.arg(0, "unsure", None) else {
        return Err(NotAsked("unsure is no list".to_owned()));
    };
    let mut out = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let Value::Array(items) = pair else {
            return Err(NotAsked("unsure holds no (words, check, heard)".to_owned()));
        };
        let (Some(words), Some(check), Some(heard)) = (items.first(), items.get(1), items.get(2)) else {
            return Err(NotAsked("unsure holds no (words, check, heard)".to_owned()));
        };
        let words = match words {
            Value::Array(lines) => lines.clone(),
            Value::Object(map) => {
                map.get("lines").and_then(Value::as_array).cloned().ok_or_else(|| NotAsked("words holds no lines".to_owned()))?
            }
            _ => return Err(NotAsked("words is no list of lines".to_owned())),
        };
        // words given where their check or the ear's answer belongs are no mapping in Python
        let mapping = |of: &Value, name: &str| {
            let of = of.as_object().filter(|of| !of.contains_key("check"));
            of.cloned().ok_or_else(|| NotAsked(format!("{name} is no object")))
        };
        out.push((words, mapping(check, "check")?, mapping(heard, "heard")?));
    }
    Ok(out)
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_known" => answered(songs::known(&words(args, 0, "words")?)),
        "_doubted" => answered(songs::doubted(
            &args.read::<Map<String, Value>>(0, "check", None)?,
            &args.read::<Map<String, Value>>(1, "heard", None)?,
        )),
        "_refused" => answered(songs::refused(
            &args.read::<Map<String, Value>>(0, "check", None)?,
            &args.read::<Map<String, Value>>(1, "heard", None)?,
        )),
        "_likeliest" => {
            let decoded = unsure(args)?;
            let Some(Value::Array(pairs)) = args.arg(0, "unsure", None) else {
                return Err(NotAsked("unsure is no list".to_owned()));
            };
            match songs::likeliest(decoded.iter().map(|(_, check, heard)| (check, heard))) {
                Ok(Some(index)) => got(pairs.get(index).cloned().unwrap_or(Value::Null)),
                Ok(None) => got(Value::Null),
                Err(wrong) => raised(wrong),
            }
        }
        "_said" => {
            answered(songs::said(&args.read::<Map<String, Value>>(0, "check", None)?, &args.read::<Map<String, Value>>(1, "heard", None)?))
        }
        "unheard" => answered(songs::unheard(&args.read::<Map<String, Value>>(0, "track", None)?, &words(args, 1, "known")?)),
        "written_lines" => got(songs::written_lines(&args.read::<String>(0, "lyrics", None)?)),
        "_confirmed" => {
            let track = args.read::<Map<String, Value>>(0, "track", None)?;
            let words = words(args, 1, "words")?;
            let check = args.read::<Map<String, Value>>(2, "check", None)?;
            let mut heard = args.read::<Map<String, Value>>(3, "heard", None)?;
            let result = match songs::confirmed(&track, &words, &check, &mut heard) {
                Ok(result) => result,
                Err(wrong) => return raised(wrong),
            };
            Ok(Answer::After(value(result)?, Map::from_iter([("3".to_owned(), value(heard)?)])))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
