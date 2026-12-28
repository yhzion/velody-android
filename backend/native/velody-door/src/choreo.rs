use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use velody_logic::choreo::{self, Fault, Repertoire};

static REPERTOIRE: LazyLock<Result<Repertoire, Fault>> = LazyLock::new(|| {
    Repertoire::new(include_str!("../../../stage/web/dance/dances.json"), include_str!("../../../stage/web/dance/recorded.json"))
});

fn told<T: serde::Serialize>(result: Result<T, Fault>) -> Asked {
    match result {
        Ok(of) => got(of),
        Err(Fault::Key(_)) => Ok(Answer::Raises("KeyError")),
        Err(Fault::Index) => Ok(Answer::Raises("IndexError")),
        Err(Fault::NoMove) => Ok(Answer::Raises("ZeroDivisionError")),
        Err(why) => Err(NotAsked(format!("a value no typed caller could give: {why}"))),
    }
}

/// The lines of a song by their number: a dict of the case with keys that are numbers.
fn words(args: &Args) -> Result<BTreeMap<i64, String>, NotAsked> {
    match args.arg(2, "text", None) {
        Some(Value::Object(map)) if map.is_empty() => Ok(BTreeMap::new()),
        _ => Ok(args.read::<Vec<(i64, String)>>(2, "text", None)?.into_iter().collect()),
    }
}

fn optional(args: &Args, place: usize, name: &str) -> Result<Option<Map<String, Value>>, NotAsked> {
    match args.arg(place, name, None) {
        Some(Value::Null) | None => Ok(None),
        Some(_) => args.read(place, name, None).map(Some),
    }
}

/// A dict with text keys, and its lines numbered in whole numbers.
fn typed(section: &Value) -> bool {
    section.is_object() && section.get("lines").and_then(Value::as_array).is_none_or(|lines| !lines.iter().any(Value::is_f64))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let repertoire = REPERTOIRE.as_ref().map_err(|why| NotAsked(why.to_string()))?;
    let track = || args.read::<Map<String, Value>>(0, "track", None);
    match name {
        "by_rule" => {
            let sheet = match args.arg(1, "sheet", None) {
                Some(Value::Null) | None => None,
                Some(_) => Some(args.read::<BTreeMap<String, String>>(1, "sheet", None)?),
            };
            told(choreo::by_rule(&track()?, sheet.as_ref()))
        }
        "_told" => told(repertoire.told()),
        "made" => told(repertoire.made(&track()?, &args.read(1, "plan", None)?)),
        "read" => told(repertoire.read(&args.read::<String>(0, "text", None)?, args.integer(1, "sections", None)?)),
        "_song" if args.arg(1, "sections", None).and_then(Value::as_array).is_some_and(|all| !all.iter().all(typed)) => {
            Err(NotAsked("a section no typed caller could give".to_owned()))
        }
        "_song" => told(choreo::song(
            &track()?,
            &args.read::<Vec<Value>>(1, "sections", None)?,
            &words(args)?,
            &args.read(3, "sheet", None)?,
            optional(args, 4, "beats")?.as_ref(),
        )),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
