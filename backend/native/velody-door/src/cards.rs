use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::LazyLock;
use velody_logic::cards::{self, Card, Object, Photo};
use velody_logic::cues::Patterns;
use velody_logic::py::{date::DateTime, value};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

#[derive(Deserialize)]
struct Popup {
    answer: AnswerSoFar,
}
#[derive(Deserialize)]
struct AnswerSoFar {
    now: BTreeMap<String, Value>,
    data: Object,
}

/// Every card says what form it has.
fn form(args: &Args) -> Result<Object, NotAsked> {
    let form: Object = args.read(0, "form", None)?;
    if form.get("form").is_none_or(|name| !name.is_string()) {
        return Err(NotAsked("a card without a form".to_owned()));
    }
    Ok(form)
}
fn said(now: &Value) -> Result<Vec<String>, NotAsked> {
    let patterns = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    let texts = |now: &Value| -> Option<Vec<String>> {
        let now = now.as_object()?;
        let cues: Option<Vec<_>> = now.iter().map(|(name, cue)| Some((name.as_str(), cue.as_str()?))).collect();
        cards::said_in(patterns, cues?).ok()
    };
    texts(now).ok_or_else(|| NotAsked("now: a cue that is no text".to_owned()))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    args.json_keys()?;
    let most = || match args.read::<usize>(1, "most", None)? {
        0 => Err(NotAsked("a card without room".to_owned())),
        most => Ok(most),
    };
    match name {
        "_words" => got(cards::words(args.arg(0, "value", None), most()?)),
        "_kept" => got(cards::kept(&args.texts(0, "parts")?, most()?)),
        "_json" => got(cards::json_in(&args.text(0, "answer")?)),
        "plain" => got(cards::plain(&args.read::<Card>(0, "card", None)?)),
        "life" => got(cards::life(&form(args)?, args.flag(1, "asked", false)?, &args.read(2, "kind", Some(String::new()))?)),
        "with_room" => {
            let form = form(args)?;
            if form.get("facts").is_some_and(|facts| !facts.is_array()) {
                return Err(NotAsked("facts are a list".to_owned()));
            }
            got(cards::with_room(form))
        }
        "with_photo" => {
            let form: Object = args.read(0, "form", None)?;
            if !form.get("source").is_some_and(Value::is_string) {
                return Err(NotAsked("a form without a source".to_owned()));
            }
            got(cards::with_photo(form, &args.read(1, "picture", None)?))
        }
        "formed" => {
            let photos: Vec<Photo> = args.read(1, "photos", None)?;
            match cards::formed(&args.read(0, "raw", None)?, &photos, &args.read(2, "known", Some(String::new()))?) {
                Ok(form) => got(form),
                Err(cards::NoList) => Ok(Answer::Raises("TypeError")),
            }
        }
        "said_in" => got(said(args.arg(0, "now", None).unwrap_or(&Value::Null))?),
        "Popup.form" => {
            let Popup { answer } = args.read(0, "self", None)?;
            let said = said(&Value::Object(answer.now.into_iter().collect()))?;
            let shown = |m: &&Value| m.get("kind").and_then(Value::as_str) == Some("photo") && m.get("key").is_some_and(value::truthy);
            let photo = match answer.data.get("materials").and_then(Value::as_array).and_then(|all| all.iter().find(shown)) {
                Some(photo) => Some(serde_json::from_value::<Photo>(photo.clone()).map_err(|e| NotAsked(e.to_string()))?),
                None => None,
            };
            got(cards::popup(&said, photo.as_ref()))
        }
        "worked_out" => {
            let now = DateTime::fromisoformat(&args.now).map_err(|error| NotAsked(error.to_string()))?;
            match cards::worked_out(&args.read(0, "card", None)?, now) {
                Ok(card) => got(card),
                Err(error) => Ok(Answer::Raises(error.name())),
            }
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
