use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::{answer, map};
use serde_json::Value;
use velody_logic::microsoft::{self, Person};

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_name" => got(microsoft::name(&args.text(0, "id_token")?)),
        "_utc" => answer(microsoft::utc(args.read(0, "at", None)?)),
        "_at" => match map(args, 0, "one")?.get("receivedDateTime") {
            Some(Value::String(written)) => answer(microsoft::at(written)),
            _ => Err(NotAsked("a mail says when it came".to_owned())),
        },
        "_whom" => got(microsoft::whom(args.json_keys()?.read::<Option<Person>>(0, "one", None)?.as_ref())),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
