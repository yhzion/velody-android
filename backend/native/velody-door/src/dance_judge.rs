use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::Value;
use velody_logic::dance_judge::{measured, picked, unfit};
use velody_logic::py::raised::Raised;

fn answered<T: serde::Serialize>(of: Result<T, Raised>) -> Asked {
    match of {
        Ok(value) => got(value),
        Err(Raised::Python(name)) => Ok(Answer::Raises(name)),
        Err(Raised::Ours(name, words)) => Ok(Answer::Says(name, words)),
        Err(Raised::Pattern(wrong)) => Err(wrong.into()),
    }
}

fn arg<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "unfit" => answered(unfit(arg(args, 0, "seen")?)),
        "measured" => {
            let number = |place, name| args.read::<f64>(place, name, None);
            answered(measured(arg(args, 0, "seen")?, number(1, "worth")?, number(2, "match")?))
        }
        // the reading of the model's answer, the part of `pick` after `ask`
        "picked" => answered(picked(&args.text(0, "said")?, args.read::<usize>(1, "videos", None)?)),
        other => Err(NotAsked(format!("unknown function {other}"))),
    }
}
