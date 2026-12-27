use crate::args::{Args, Asked, NotAsked, got};
use std::collections::BTreeSet;
use velody_logic::roles::{self, Entry};

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let entry = || args.read::<Entry>(0, "entry", None);
    match name {
        "extract_json_object" => got(roles::extract_json_object(&args.read::<String>(0, "text", None)?)),
        "_effort" => got(roles::effort(&entry()?, args.read(1, "thinks", None)?)),
        "_skips_thought" => got(roles::skips_thought(&entry()?, args.read(1, "thinks", None)?, &BTreeSet::new())),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
