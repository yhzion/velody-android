use crate::args::{Answer, Args, Asked, NotAsked, got, value as args_value};
use serde_json::{Map, Value};
use velody_logic::cues::Box;
use velody_logic::prompts::{self, PromptError, Size};
use velody_logic::py::date::DateTime;

fn answer<T: serde::Serialize>(result: Result<T, PromptError>) -> Asked {
    match result {
        Ok(value) => got(value),
        Err(error) => Ok(Answer::Raises(error.py_exception())),
    }
}

fn mutation(value: Result<Value, PromptError>, before: Option<Map<String, Value>>, after: Map<String, Value>) -> Asked {
    match value {
        Ok(value) if before.is_some_and(|before| before != after) => {
            let after_value = args_value(Value::Object(after))?;
            Ok(Answer::After(args_value(value)?, Map::from_iter([("2".to_owned(), after_value)])))
        }
        Ok(value) => got(value),
        Err(error) => Ok(Answer::Raises(error.py_exception())),
    }
}

fn now(args: &Args) -> Result<DateTime, NotAsked> {
    DateTime::fromisoformat(&args.now).map_err(|error| NotAsked(format!("bad now {}: {error}", args.now)))
}

fn optional<T: serde::de::DeserializeOwned>(
    args: &Args,
    place: usize,
    name: &str,
    default: Option<Option<T>>,
) -> Result<Option<T>, NotAsked> {
    if args.arg(place, name, None).is_some_and(|value| !velody_logic::py::value::truthy(value)) {
        Ok(None)
    } else {
        args.read(place, name, default)
    }
}

fn feelings() -> Result<&'static str, NotAsked> {
    // Read the same asset as song_acting.feelings, without runtime IO.
    static NAMES: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| {
        let source = include_str!("../../../stage/web/face.js");
        let (_, emotions) = source.split_once("export const EMOTIONS = {")?;
        let body = emotions.split_once("\n};").map_or(emotions, |(body, _)| body);
        Some(
            body.lines()
                .filter_map(|line| {
                    let (name, _) = line.strip_prefix("  ")?.split_once(": { at:")?;
                    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase())).then_some(name)
                })
                .collect::<Vec<_>>()
                .join(" "),
        )
    });
    NAMES.as_deref().ok_or_else(|| NotAsked("stage asset has no EMOTIONS table".to_owned()))
}

/// Lower tagged dictionaries without losing key types where Python returns them verbatim.
fn plain_dict(node: &Value, keep_keys: bool) -> Result<Value, NotAsked> {
    match node {
        Value::Object(map) if map.len() == 1 && map.contains_key("$dict") => {
            let Some(pairs) = map.get("$dict").and_then(Value::as_array) else {
                return Err(NotAsked("$dict is not a list of pairs".to_owned()));
            };
            let mut out = Map::new();
            for pair in pairs {
                let Some([key, val]) = pair.as_array().map(Vec::as_slice) else {
                    return Err(NotAsked("$dict entry is not a pair".to_owned()));
                };
                let text = key.as_str().or_else(|| key.get("$str").and_then(Value::as_str));
                let key = if keep_keys && text.is_none_or(|s| s.starts_with(KEY)) {
                    let wrapped = Args::from_line(&serde_json::json!({"args": [key]}));
                    let key = wrapped.positional.first().ok_or_else(|| NotAsked("missing dict key".to_owned()))?;
                    format!("{KEY}{key}")
                } else {
                    dict_key(key)?
                };
                if out.contains_key(&key) {
                    return Err(NotAsked("dict key is not unique as text".to_owned()));
                }
                out.insert(key, plain_dict(val, keep_keys)?);
            }
            Ok(Value::Object(out))
        }
        Value::Object(map) => {
            if map.len() == 1
                && let Some(float) = map.get("$float").and_then(Value::as_str)
                && !float.parse::<f64>().is_ok_and(f64::is_finite)
            {
                return Err(NotAsked(format!("number JSON cannot hold: {float}")));
            }
            map.iter().map(|(k, v)| Ok((k.clone(), plain_dict(v, keep_keys)?))).collect::<Result<Map<_, _>, NotAsked>>().map(Value::Object)
        }
        Value::Array(items) => items.iter().map(|item| plain_dict(item, keep_keys)).collect::<Result<Vec<_>, NotAsked>>().map(Value::Array),
        other => Ok(other.clone()),
    }
}

fn dict_key(key: &Value) -> Result<String, NotAsked> {
    match key {
        Value::String(text) => Ok(text.clone()),
        Value::Bool(is) => Ok(if *is { "true".to_owned() } else { "false".to_owned() }),
        Value::Null => Ok("null".to_owned()),
        Value::Number(number) => {
            if let Some(i) = number.as_i64() {
                Ok(i.to_string())
            } else if let Some(u) = number.as_u64() {
                Ok(u.to_string())
            } else {
                number
                    .as_f64()
                    .filter(|number| number.is_finite())
                    .map(velody_logic::py::num::float_str)
                    .ok_or_else(|| NotAsked("dict key is not a number".to_owned()))
            }
        }
        Value::Object(map) if map.len() == 1 => {
            let Some((tag, inner)) = map.iter().next() else { return Err(NotAsked("empty dict key".to_owned())) };
            match tag.as_str() {
                "$str" => inner.as_str().map(str::to_owned).ok_or_else(|| NotAsked("dict key is no text".to_owned())),
                "$int" => inner.as_i64().map(|i| i.to_string()).ok_or_else(|| NotAsked("dict key is no int".to_owned())),
                "$bool" => inner
                    .as_bool()
                    .map(|is| if is { "true".to_owned() } else { "false".to_owned() })
                    .ok_or_else(|| NotAsked("dict key is no bool".to_owned())),
                "$none" => Ok("null".to_owned()),
                "$float" => inner
                    .as_str()
                    .and_then(|text| text.parse::<f64>().ok())
                    .filter(|number| number.is_finite())
                    .map(velody_logic::py::num::float_str)
                    .ok_or_else(|| NotAsked("dict key is a number JSON cannot hold".to_owned())),
                _ => Err(NotAsked("dict key is no text".to_owned())),
            }
        }
        _ => Err(NotAsked("dict key is no text".to_owned())),
    }
}

// The door returns dictionaries with non-string keys as pairs.
const KEY: &str = "\0prompt-key:";

fn restore_keys(node: Value) -> Value {
    match node {
        Value::Object(map) if map.keys().any(|key| key.starts_with(KEY)) => Value::Array(
            map.into_iter()
                .map(|(key, val)| {
                    let original = key.strip_prefix(KEY).and_then(|s| serde_json::from_str(s).ok());
                    Value::Array(vec![original.unwrap_or(Value::String(key)), restore_keys(val)])
                })
                .collect(),
        ),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, val)| (key, restore_keys(val))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(restore_keys).collect()),
        other => other,
    }
}

pub(crate) fn call_line(name: &str, case: &Value) -> Asked {
    let keep_keys = matches!(name, "_drawable" | "_road" | "_days" | "one_day" | "shown" | "the_map");
    let mut plain = case.clone();
    for key in ["args", "kwargs"] {
        if let Some(value) = plain.get_mut(key) {
            *value = plain_dict(value, keep_keys)?;
        }
    }
    match call(name, &Args::from_line(&plain), &Args::tagged(case))? {
        Answer::Got(value) if keep_keys => got(restore_keys(value)),
        Answer::After(value, after) if keep_keys => {
            Ok(Answer::After(restore_keys(value), after.into_iter().map(|(key, val)| (key, restore_keys(val))).collect()))
        }
        answer => Ok(answer),
    }
}

fn room(args: &Args, tagged: &Args, place: usize, default: Option<prompts::Room>) -> Result<prompts::Room, NotAsked> {
    if args.arg(place, "room", None).is_none() {
        return default.ok_or_else(|| NotAsked("missing argument room".to_owned()));
    }
    let coordinates: Box = args.read(place, "room", None)?;
    // Python's tuple FULL compares unequal to a list with the same coordinates.
    let tuple = tagged.arg(place, "room", None).is_some_and(|raw| raw.get("$tuple").is_some());
    Ok(if tuple && coordinates == velody_logic::cues::FULL { prompts::Room::Full } else { prompts::Room::Placed(coordinates) })
}

fn call(name: &str, args: &Args, tagged: &Args) -> Asked {
    macro_rules! read {
            ($ty:ty, $place:expr, $name:literal $(, $default:expr)?) => {
                args.read::<$ty>($place, $name, None $(.or(Some($default)))?)?
            };
        }
    macro_rules! map {
            ($place:literal, $name:literal) => { Value::Object(read!(Map<String, Value>, $place, $name)) };
        }
    macro_rules! hand {
        ($i:literal, $p:literal, $b:literal, $c:literal, $s:literal) => {
            prompts::Hand {
                hand_id: read!(String, $i, "hand_id"),
                place: read!(String, $p, "place"),
                brief: read!(String, $b, "brief"),
                choices: read!(Vec<Value>, $c, "choices", Vec::new()),
                standing: optional(args, $s, "standing", Some(None))?,
            }
        };
    }
    match name {
        "fonts_block" => answer(prompts::fonts_block(&Value::Array(read!(Vec<Value>, 0, "catalog")))),
        "system_prompt" => answer(prompts::system_prompt(&Value::Array(read!(Vec<Value>, 0, "catalog")), feelings()?)),
        "_json" => got(prompts::_json(&read!(Value, 0, "data"))),
        "safe_size" => answer(
            prompts::safe_size(&map!(0, "hello")).map(|(w, h)| [velody_logic::py::num::int_value(w), velody_logic::py::num::int_value(h)]),
        ),
        "screen_note" => answer(prompts::screen_note(&map!(0, "hello"), room(args, tagged, 1, Some(prompts::Room::Full))?)),
        "size_of" => answer(prompts::size_of(&read!(String, 0, "place"), &map!(1, "hello"))),
        "_drawable" => {
            let before = read!(Option<Map<String, Value>>, 2, "paths", None);
            let mut paths = before.clone().unwrap_or_default();
            let size = match args.arg(1, "size", None) {
                Some(size) if velody_logic::py::value::truthy(size) => Some(read!(Size, 1, "size")),
                _ => None,
            };
            mutation(prompts::_drawable(&read!(Value, 0, "data"), size, &mut paths), before, paths)
        }
        "_road" => {
            let before = read!(Map<String, Value>, 2, "paths");
            let mut paths = before.clone();
            mutation(prompts::_road(&read!(Value, 0, "points"), read!(Size, 1, "size"), &mut paths), Some(before), paths)
        }
        "_turns" => answer(prompts::_turns(&Value::Array(read!(Vec<Value>, 0, "series")))),
        "_standing" => answer(prompts::_standing(&read!(Map<String, Value>, 0, "parts"), &map!(1, "hello"))),
        "is_look" => got(prompts::is_look(&read!(String, 0, "label"))),
        "looked_up" => answer(prompts::looked_up(&map!(0, "data"))),
        "_said" => answer(prompts::_said(&read!(String, 0, "ask"), &map!(1, "data"), now(args)?)),
        "_choices" => got(prompts::_choices(&read!(Vec<Value>, 0, "choices"), &read!(String, 1, "where", String::new()))),
        "_before" => got(prompts::_before(optional::<Vec<String>>(args, 0, "before", None)?.as_deref())),
        "light_prompt" => answer(prompts::light_prompt(
            &read!(String, 0, "ask"),
            &map!(1, "hello"),
            optional::<Vec<String>>(args, 2, "before", Some(None))?.as_deref(),
            &read!(String, 3, "past", String::new()),
            now(args)?,
        )),
        "names_prompt" => answer(prompts::names_prompt(&read!(String, 0, "ask"), &map!(1, "hello"))),
        "more_prompt" => answer(prompts::more_prompt(
            &read!(String, 0, "ask"),
            &read!(Value, 1, "data"),
            &map!(2, "hello"),
            &read!(Vec<String>, 3, "world"),
            &read!(String, 4, "aside", String::new()),
            now(args)?,
        )),
        "drawn" => answer(prompts::drawn(&read!(String, 0, "cue"), &read!(Value, 1, "data"), read!(Size, 2, "size"))),
        "_named" => answer(prompts::_named(&read!(String, 0, "cue"), &read!(Map<String, Value>, 1, "paths"))),
        "_days" => got(prompts::_days(&map!(0, "data"))),
        "_day" => got(prompts::_day(&read!(prompts::Day, 0, "day"), read!(bool, 1, "places", true))),
        "entries" => answer(prompts::entries(&map!(0, "data"))),
        "one_day" => got(prompts::one_day(&map!(0, "data"))),
        "day_cue" => answer(prompts::day_cue(&map!(0, "data"), &read!(String, 1, "place"), &map!(2, "hello"))),
        "figure" => answer(prompts::figure(&read!(prompts::Material, 0, "material"), &read!(String, 1, "style", String::new()))),
        "credit" => got(prompts::credit(&read!(prompts::Material, 0, "material"))),
        "thing_figure" => {
            answer(prompts::thing_figure(&read!(prompts::Material, 0, "material"), &read!(String, 1, "place"), &map!(2, "hello")))
        }
        "shown" => answer(prompts::shown(&map!(0, "data"), optional(args, 1, "thing", None)?.as_ref())),
        "thing_cue" => {
            answer(prompts::thing_cue(&read!(Vec<prompts::Material>, 0, "things"), &read!(String, 1, "place"), &map!(2, "hello")))
        }
        "the_map" => answer(prompts::the_map(&map!(0, "data"))),
        "map_cues" => answer(prompts::map_cues(&read!(prompts::Material, 0, "material"), read!(Box, 1, "lead"), &map!(2, "hello"))),
        "thing_brief" => answer(prompts::thing_brief(
            &read!(prompts::Material, 0, "material"),
            &read!(String, 1, "brief"),
            &read!(String, 2, "place"),
            &map!(3, "hello"),
        )),
        "opening_prompt" => answer(prompts::opening_prompt(
            &read!(String, 0, "ask"),
            &read!(Value, 1, "data"),
            &map!(2, "hello"),
            &read!(String, 3, "light", String::new()),
            &read!(Vec<Value>, 4, "choices", Vec::new()),
            read!(bool, 5, "optional", false),
            now(args)?,
        )),
        "_whole" => answer(prompts::_whole(&read!(String, 0, "hand_id"), &map!(1, "data"), &read!(Vec<Value>, 2, "choices"))),
        "hand_prompt" => answer(prompts::hand_prompt(
            &read!(String, 0, "ask"),
            &read!(Value, 1, "data"),
            &map!(2, "hello"),
            &read!(Vec<String>, 3, "world"),
            &hand!(4, 5, 6, 8, 9),
            &read!(Vec<String>, 7, "others", Vec::new()),
            now(args)?,
        )),
        "richer_prompt" => answer(prompts::richer_prompt(
            &read!(String, 0, "ask"),
            &read!(Value, 1, "data"),
            &map!(2, "hello"),
            &hand!(3, 4, 5, 8, 9),
            &read!(Vec<String>, 6, "mine"),
            &read!(Vec<String>, 7, "around"),
            now(args)?,
        )),
        "revise_prompt" => answer(prompts::revise_prompt(
            &read!(String, 0, "ask"),
            &read!(Value, 1, "data"),
            &map!(2, "hello"),
            room(args, tagged, 3, None)?,
            &read!(Vec<String>, 4, "shown"),
            &read!(String, 5, "why"),
            now(args)?,
        )),
        "unify" => answer(prompts::unify(&read!(String, 0, "cue"))),
        "composition" => answer(prompts::composition(&read!(Map<String, Value>, 0, "now"), &read!(String, 1, "great"))),
        "neighbours" => answer(prompts::neighbours(&read!(Map<String, Value>, 0, "hands"), &read!(String, 1, "but"))),
        _ => Err(NotAsked(format!("unknown prompts function: {name}"))),
    }
}
