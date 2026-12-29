use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::{answer, map};
use serde_json::{Map, Value};
use velody_logic::growth;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "habits" => {
            let written = map(args, 0, "outcomes")?;
            let mut outcomes = Vec::with_capacity(written.len());
            for (kind, how) in written {
                let how: Map<String, Value> = serde_json::from_value(how).map_err(|wrong| NotAsked(wrong.to_string()))?;
                let counted = how.into_iter().map(|(what, n)| Some((what, n.as_i64()?))).collect::<Option<Vec<_>>>();
                outcomes.push((kind, counted.ok_or_else(|| NotAsked("a count is a whole number".to_owned()))?));
            }
            got(growth::habits(&outcomes).into_iter().map(|(kind, how)| (kind.to_owned(), how.word().into())).collect::<Map<_, _>>())
        }
        "told" => {
            let liked = map(args, 0, "liked")?;
            let liked: Vec<(&str, &str)> = liked.iter().map(|(kind, how)| (kind.as_str(), how.as_str().unwrap_or_default())).collect();
            got(growth::told(liked.iter().copied()))
        }
        "errors" => {
            let lines = args.texts(1, "lines")?;
            let found = growth::errors(&args.text(0, "service")?, lines.iter().map(String::as_str));
            answer(found.map(|found| found.0.into_iter().map(|(mistake, times)| (mistake, times.into())).collect::<Map<_, _>>()))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
