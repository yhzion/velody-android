use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::{answer, map};
use velody_logic::google_read;
use velody_logic::py::value;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "gmail" => answer(google_read::gmail(&args.read(0, "asked", None)?)),
        "_who" => {
            let message = map(args, 0, "message")?;
            let names = message.get("addressDisplayNames").filter(|names| value::truthy(names));
            if names.is_some_and(|names| names.as_array().is_none_or(|names| names.iter().any(|one| !one.is_object()))) {
                return Err(NotAsked("names are a list of objects".to_owned()));
            }
            got(google_read::who(&message))
        }
        "_at" => answer(google_read::at(&map(args, 0, "message")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
