use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use velody_logic::memory::{self, Corrections, Patterns, Periods, Role, SuggestionStatus, Turn};
use velody_logic::py::date::{Date, DateTime};

static SECRETS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);
static CORRECTIONS: LazyLock<Result<Corrections, String>> = LazyLock::new(Corrections::load);
static PERIODS: LazyLock<Result<Periods, String>> = LazyLock::new(Periods::load);

fn loaded<T>(rules: &'static LazyLock<Result<T, String>>) -> Result<&'static T, NotAsked> {
    rules.as_ref().map_err(|wrong| NotAsked(wrong.clone()))
}

fn stored() -> Asked {
    Err(NotAsked("goes on to the database".to_owned()))
}

/// The methods of the store that answer before they reach the database.
fn method(name: &str, args: &Args) -> Asked {
    let text = |place, name| args.read::<String>(place, name, None);
    let maybe = |place, name| args.read::<Option<String>>(place, name, None).map(Option::unwrap_or_default);
    let store: Map<String, Value> = args.read(0, "self", None)?;
    let hushed = || store.get("_hushed").and_then(Value::as_f64).ok_or_else(|| NotAsked("no _hushed".to_owned()));
    let now = || {
        let now = DateTime::fromisoformat(&args.now).and_then(DateTime::timestamp);
        now.map_err(|wrong| NotAsked(wrong.to_string()))
    };
    match name {
        "hush" => {
            let mut after = store.clone();
            after.insert("_hushed".to_owned(), json!(memory::hush(hushed()?, now()?, args.number(1, "seconds")?)));
            Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), Value::Object(after))])))
        }
        "record" => match Role::of(&text(1, "role")?) {
            None => Ok(Answer::Raises("ValueError")),
            Some(role) => match memory::recorded(role, &maybe(2, "text")?, hushed()?, now()?) {
                None => got(0),
                Some(_) => stored(),
            },
        },
        "learn_correction" => match memory::to_learn(&maybe(1, "wrong")?, &maybe(2, "right")?) {
            None => got(Value::Null),
            Some(_) => stored(),
        },
        "detect_correction" => got(loaded(&CORRECTIONS)?.detect(&text(1, "text")?)?),
        "distill" => {
            let has_model = store.get("llm").is_some_and(|model| !model.is_null());
            memory::not_distilled(has_model, args.read(1, "max_turns", Some(60))?).map_or_else(stored, got)
        }
        "recent_transcript" => {
            if args.read::<i64>(1, "max_chars", Some(1200))? <= 0 {
                got("")
            } else {
                stored()
            }
        }
        "mark_suggestion" => {
            if SuggestionStatus::of(&text(2, "status")?).is_some() {
                stored()
            } else {
                Ok(Answer::Raises("ValueError"))
            }
        }
        "keep_task" => {
            if loaded(&SECRETS)?.kept_result(&text(2, "order")?, "").is_none() {
                got(Value::Null)
            } else {
                stored()
            }
        }
        _ => Err(NotAsked(format!("not ported: Memory.{name}"))),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    if let Some(name) = name.strip_prefix("Memory.") {
        return method(name, args);
    }
    let text = |place, name| args.read::<String>(place, name, None);
    match name {
        "_extract_terms" => got(memory::extract_terms(&text(0, "text")?)),
        "is_secret" => got(loaded(&SECRETS)?.is_secret(&text(0, "text")?)),
        "_clean_term" => got(loaded(&CORRECTIONS)?.clean_term(&text(0, "term")?)?),
        "_detect_correction" => got(loaded(&CORRECTIONS)?.detect(&text(0, "text")?)?),
        "_parse_json_object" => {
            args.json_keys()?;
            match args.arg(0, "raw", None) {
                Some(Value::String(written)) => got(memory::parse_json_object(written)),
                Some(object @ Value::Object(_)) => got(object),
                Some(_) => got(Value::Null),
                None => Err(NotAsked("missing argument raw".to_owned())),
            }
        }
        "_fit_lines" => got(memory::fit_lines(args.read::<Vec<String>>(0, "lines", None)?, args.read(1, "max_chars", None)?)),
        "period" => {
            let when = args.read::<Option<String>>(0, "when", None)?.unwrap_or_default();
            match loaded(&PERIODS)?.read(&when, args.read::<Date>(1, "today", None)?) {
                Ok(period) => got(period),
                Err(wrong) => Ok(Answer::Raises(wrong.py_exception())),
            }
        }
        "_day_and_time" => match memory::day_and_time(args.number(0, "ts")?) {
            Ok(said) => got(said),
            Err(wrong) => Ok(Answer::Raises(wrong.py_exception())),
        },
        "_talks" => got(memory::talks(&args.read::<Vec<Turn>>(0, "turns", None)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
