use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::Value;
use std::path::Path;
use velody_logic::editions::{self, Error};
use velody_logic::premium_build;

fn answer(result: Result<impl serde::Serialize, Error>) -> Asked {
    match result {
        Ok(value) => got(value),
        Err(why) => Ok(Answer::Raises(why.name())),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        // what premium_build writes is what the ledger writes
        "_text" => answer(editions::json(&args.read::<Value>(0, "value", None)?, false)),
        "_home" => got(premium_build::home(Path::new(&args.text(0, "folder")?), &args.text(1, "recording")?, &args.text(2, "edition")?)),
        "_check_calibration" => {
            let told = args.read::<Value>(0, "told", None)?;
            let what = args.text(1, "what")?;
            answer(premium_build::check_calibration(&told, format_args!("{what}")))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
