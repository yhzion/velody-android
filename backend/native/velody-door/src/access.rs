use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::access;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        // The recorded calls were made before anybody was named.
        "trusted" => got(access::trusted(&args.read::<Option<String>>(0, "address", None)?.unwrap_or_default(), &[])),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
