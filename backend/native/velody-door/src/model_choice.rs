use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Map, Value};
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
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
