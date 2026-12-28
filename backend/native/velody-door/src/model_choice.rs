use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::helpers::answer;
use serde_json::{Map, Value, json};
use velody_logic::model_choice;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    args.json_keys()?;
    match name {
        "shaped" => {
            let payload: Map<String, Value> = args.read(0, "payload", None)?;
            if payload.get("reasoning_effort").is_some_and(|effort| !effort.is_null() && !effort.is_string())
                || payload.get("stream").is_some_and(|stream| !stream.is_boolean())
            {
                return Err(NotAsked("an effort is a text, a stream is or is not".to_owned()));
            }
            got(model_choice::shaped(payload).map_err(|e| NotAsked(format!("{e:?}")))?)
        }
        "_text" => match model_choice::answer_in(&args.read(0, "response", None)?) {
            Ok(said) => got(said),
            Err(_) => Ok(Answer::Raises("ValueError")),
        },
        "_can_talk" => answer(model_choice::can_talk(&args.read(0, "model", None)?)),
        "_provider" => got(model_choice::provider(&args.text(0, "id")?)),
        "_standing" => answer(model_choice::standing(&args.text(0, "id")?)),
        "readable" => answer(model_choice::readable(&args.text(0, "id")?)),
        "_spell" => answer(model_choice::spell(args.texts(0, "words")?.iter().map(String::as_str))),
        "_moment" => answer(model_choice::moment(&args.text(0, "utc")?)),
        "offered" => got(model_choice::ROLES.map(|role| json!({"id": role.id, "title": role.title, "about": role.about}))),
        // The judge's home holds no choice of his: every role has its own.
        "pool" => {
            let role = args.text(0, "role")?;
            match model_choice::ROLES.iter().find(|one| one.id == role) {
                Some(role) => got(model_choice::pool(role, None)),
                None => Ok(Answer::Raises("KeyError")),
            }
        }
        "_sheet" => got(model_choice::SHEET),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
