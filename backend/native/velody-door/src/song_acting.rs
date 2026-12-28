use crate::args::{Answer, Args, Asked, NotAsked, got};
use velody_logic::song_acting::{self, Fault};

fn told<T: serde::Serialize>(result: Result<T, Fault>) -> Asked {
    match result {
        Ok(of) => got(of),
        Err(Fault::Missing) => Ok(Answer::Raises("IndexError")),
        Err(why) => Err(NotAsked(why.to_string())),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_object" => told(song_acting::object(&args.text(0, "text")?, &args.text(1, "name")?)),
        "feelings" => told(song_acting::feelings(include_str!("../../../stage/web/face.js"))),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
