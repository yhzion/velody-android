use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::models;

/// What of `stage/models.py` is a rule alone; who rests, waits and answers is judged in the sealed world.
pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "provider" => got(models::provider(&args.text(0, "model")?)),
        "line_up" => got(models::line_up(&args.text(0, "model")?, |_| false)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
