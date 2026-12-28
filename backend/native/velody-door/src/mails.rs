use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::answer;
use serde_json::{Map, Value};
use velody_logic::mails;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "account_of" => got(mails::account_of(&args.text(0, "id")?)),
        "movable" => {
            let ids = args.texts(0, "ids")?;
            answer(mails::movable(ids.iter().map(String::as_str), args.read(1, "to", None)?))
        }
        "_missed" => {
            let parts: Vec<Vec<Map<String, Value>>> = args.json_keys()?.read(0, "parts", None)?;
            answer(mails::missed(parts.iter().flatten(), args.integer(1, "count", None)?))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
