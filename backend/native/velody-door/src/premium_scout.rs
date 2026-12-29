use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::Serialize;
use serde_json::Value;
use velody_logic::editions::{self, Manifest};
use velody_logic::premium_scout::{self as s, Entry, Error, Finding, Names, Renderer};

fn result(r: Result<impl Serialize, Error>) -> Asked {
    match r {
        Ok(v) => got(v),
        Err(e) => Ok(Answer::Raises(e.name())),
    }
}
fn videos(v: &Value, out: &mut Vec<Renderer>) {
    if let Some(map) = v.as_object() {
        if let Some(row) = map.get("videoRenderer").and_then(|r| serde_json::from_value(r.clone()).ok()) {
            out.push(row);
        }
        for child in map.values() {
            videos(child, out);
        }
    } else if let Some(rows) = v.as_array() {
        for child in rows {
            videos(child, out);
        }
    }
}
pub(crate) fn call(name: &str, a: &Args) -> Asked {
    let manifest = || a.read::<Manifest>(0, "m", None);
    let names = |n, key| a.read::<Names>(n, key, None);
    match name {
        "_line" => got(s::line(&a.text(0, "text")?, a.integer(1, "most", None)?)),
        "_stated" => got(s::stated(&a.text(0, "text")?)),
        "_without" => got(s::without(a.texts(0, "tokens")?, &names(1, "names")?)),
        "_differ" => got(s::differ(&names(0, "a")?, &names(1, "b")?)),
        "_asks" => result(s::asks(&manifest()?, &names(1, "dates")?, &names(2, "stages")?)),
        "_parts" => result(s::parts(&manifest()?)),
        "_findings" => result(s::findings(&manifest()?, &a.read(1, "summary", None)?)),
        "_shots" => result(s::shots(&manifest()?, &a.read::<Vec<Finding>>(1, "findings", None)?)),
        "_candidate" => {
            #[derive(serde::Deserialize)]
            struct Inputs {
                recording: s::Song,
            }
            let m: Inputs = a.read(1, "m", None)?;
            let ordered = a.read::<std::collections::BTreeMap<String, Names>>(2, "names", None)?;
            let (e, dates, stages) = (a.read(0, "e", None)?, names(3, "dates")?, names(4, "stages")?);
            result(s::candidate(&e, &m.recording, ordered.iter().map(|(k, v)| (k.as_str(), v)), &dates, &stages))
        }
        "_search" => {
            drop(a.text(0, "words")?);
            let response = a.arg(1, "response", None).filter(|v| !v.is_null()).map(|v| {
                let mut rows = Vec::new();
                videos(v, &mut rows);
                rows
            });
            got(s::search(response))
        }
        "discover" => {
            let raw = a.arg(0, "manifest", None).ok_or_else(|| NotAsked("manifest is missing".into()))?;
            let m = match editions::check(raw) {
                Ok(m) => m,
                Err(e) => return Ok(Answer::Raises(e.name())),
            };
            result(s::discover(&m, &a.read::<Vec<Option<Vec<Entry>>>>(1, "responses", Some(Vec::new()))?))
        }
        _ => Err(NotAsked(format!("unknown premium_scout function: {name}"))),
    }
}
