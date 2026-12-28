use crate::args::{Args, Asked, NotAsked, got};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use velody_logic::recall::{self, Minutes, Pieces};

static MINUTES: LazyLock<Result<Minutes, String>> = LazyLock::new(Minutes::load);

fn dict(pieces: Pieces) -> Asked {
    got(Value::Object(pieces.0.into_iter().map(|(key, piece)| (key, json!(piece))).collect::<Map<_, _>>()))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "talks" => {
            let turns: Vec<(i64, f64, String, String)> = args.read(0, "turns", None)?;
            dict(recall::talks(turns.iter().map(|(id, at, who, said)| (*id, *at, who.as_str(), said.as_str()))))
        }
        "heard" => {
            let lines: Vec<(i64, String, f64, String)> = args.read(0, "lines", None)?;
            dict(recall::heard(lines.iter().map(|(id, record, at, said)| (*id, record.as_str(), *at, said.as_str()))))
        }
        "_pairs" => {
            let pairs = recall::pairs(&args.read::<String>(0, "text", None)?);
            got(pairs.into_iter().map(|(pair, seen)| (pair, json!(seen))).collect::<Map<_, _>>())
        }
        "_plain" => {
            let minutes = MINUTES.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
            got(minutes.plain(&args.read::<String>(0, "summary", None)?)?)
        }
        "by_letters" => {
            let texts = args.texts(1, "texts")?;
            got(recall::by_letters(&args.text(0, "question")?, texts.iter().map(String::as_str)))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
