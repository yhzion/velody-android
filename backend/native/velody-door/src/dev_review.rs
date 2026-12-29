use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::{raw, stubbed};
use velody_logic::dev_review;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "faults_in" => match stubbed(raw(args, 0, "file")?, "read_text()")?.as_str() {
            Some(written) => got(dev_review::faults(written)),
            None => Err(NotAsked("a file holds a text".to_owned())),
        },
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
