use crate::args::{Args, Asked, NotAsked, got};
use serde_json::{Map, Value};
use velody_logic::protocol;

pub(crate) fn call(name: &str, args: &Args, tagged: &Args) -> Asked {
    args.json_keys()?;
    match name {
        "msg" => {
            let kind = args.text(0, "kind")?;
            let fields: Map<String, Value> = args.named.iter().filter(|(k, _)| *k != "kind").map(|(k, v)| (k.clone(), v.clone())).collect();
            for field in fields.values() {
                crate::job_queue::untagged(tagged, field)?;
            }
            got(protocol::msg(&kind, fields))
        }
        _ => Err(NotAsked(format!("unknown call: protocol.{name}"))),
    }
}
