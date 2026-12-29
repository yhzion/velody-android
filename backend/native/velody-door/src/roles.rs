use crate::args::{Args, Asked, NotAsked, got};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use velody_logic::roles::{self, Entry};

/// What the clock that only goes on shows while Python is asked.
const NOW: f64 = 5000.0;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let entry = || args.read::<Entry>(0, "entry", None);
    match name {
        "extract_json_object" => got(roles::extract_json_object(&args.read::<String>(0, "text", None)?)),
        "_effort" => got(roles::effort(&entry()?, args.read(1, "thinks", None)?)),
        "_skips_thought" => got(roles::skips_thought(&entry()?, args.read(1, "thinks", None)?, &BTreeSet::new())),
        "_asks_again" => {
            args.json_keys()?;
            let code = args
                .arg(0, "exc", None)
                .and_then(|exc| exc.pointer("/$stub/code"))
                .ok_or_else(|| NotAsked("no error with a code".to_owned()))?;
            let entry: Map<String, Value> = args.read(1, "entry", None)?;
            let timeout = entry.get("timeout").map(|timeout| timeout.as_f64().ok_or_else(|| NotAsked("timeout is no number".to_owned())));
            let behind: Vec<Value> = args.read(2, "behind", None)?;
            // nobody rests while Python is asked, and what is no entry does not count
            let resting = behind.iter().filter(|one| one.is_object()).map(|_| 0.0);
            got(roles::asks_again(code.as_i64(), timeout.transpose()?, resting, args.read(3, "since", None)?, NOW))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
