use crate::args::{Args, Asked, NotAsked};
use crate::helpers::answer;
use serde_json::{Map, Value};
use velody_logic::pr_refresh;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let text = |place, key| args.text(place, key);
    match name {
        "_main_side" => answer(pr_refresh::main_side(&text(0, "text")?, &args.texts(1, "keys")?)),
        "_sections" => answer(
            pr_refresh::sections(&text(0, "text")?)
                .map(|found| found.into_iter().map(|(heading, body)| (heading, Value::String(body))).collect::<Map<_, _>>()),
        ),
        "change_log" => {
            answer(pr_refresh::change_log(&text(0, "base")?, &text(1, "ours")?, &text(2, "main")?, &text(3, "version")?, &text(4, "day")?))
        }
        "ledger" => {
            let merged: Option<String> = args.read(3, "merged", None)?;
            let version = text(5, "version")?;
            if version.contains('\\') {
                return Err(NotAsked("a version is digits and points".to_owned()));
            }
            answer(pr_refresh::ledger(
                &text(0, "base")?,
                &text(1, "ours")?,
                &text(2, "main")?,
                merged.as_deref(),
                &text(4, "was")?,
                &version,
            ))
        }
        "_version" => answer(pr_refresh::version(&text(0, "properties")?)),
        "_next" => answer(pr_refresh::next(&text(0, "main_properties")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
