use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::Serialize;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use velody_logic::editions::{self as e, Error, Revision, Window};

thread_local! {
    // The recorded save calls share a ledger. Only the door keeps their prior revisions.
    static REVISIONS: RefCell<BTreeMap<(String, String), Revision>> = const { RefCell::new(BTreeMap::new()) };
}
fn answer(result: Result<impl Serialize, Error>) -> Asked {
    match result {
        Ok(v) => got(v),
        Err(Error::Base64(why)) => Ok(Answer::Says("Error", why)),
        Err(e) => Ok(Answer::Raises(e.name())),
    }
}
fn names(v: &Value) -> Result<Vec<&str>, NotAsked> {
    if let Some(map) = v.as_object() {
        Ok(map.keys().map(String::as_str).collect())
    } else if let Some(rows) = v.as_array() {
        rows.iter().map(|v| v.as_str().ok_or_else(|| NotAsked("name is not text".into()))).collect()
    } else if let Some(s) = v.as_str() {
        Ok(vec![s])
    } else {
        Err(NotAsked("names are a sequence or mapping".into()))
    }
}

pub(crate) fn call_line(name: &str, case: &Value) -> Asked {
    // Returning rows unchanged must retain the door's mixed-key dictionary encoding.
    if name == "_rows" {
        return call(name, &Args::from_line(case));
    }
    fn normalize(v: &Value) -> Value {
        if let Some(pairs) = v.get("$dict").and_then(Value::as_array) {
            let mut map = serde_json::Map::new();
            for pair in pairs {
                if let Some([k, v]) = pair.as_array().map(Vec::as_slice) {
                    let key = k.get("$str").and_then(Value::as_str).unwrap_or("\0mixed dictionary keys");
                    map.insert(key.to_owned(), normalize(v));
                }
            }
            return Value::Object(map);
        }
        match v {
            Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
            Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), normalize(v))).collect()),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => v.clone(),
        }
    }
    let args = Args::from_line(&normalize(case));
    call(name, &args)
}
pub(crate) fn call(name: &str, a: &Args) -> Asked {
    let arg = |i, k| a.arg(i, k, None).ok_or_else(|| NotAsked(format!("missing {k}")));
    let text = |i, k| a.text(i, k);
    let checked = |value| e::check(value);
    match name {
        "_fields" => answer(
            e::fields(arg(0, "value")?, &names(arg(2, "need")?)?, &a.arg(3, "may", None).map(names).transpose()?.unwrap_or_default())
                .map(drop),
        ),
        "_text" => answer(e::nonempty(arg(0, "value")?).map(drop)),
        "_listed" => answer(e::listed(arg(0, "value")?, &names(arg(1, "known")?)?)),
        "_rows" => answer(e::rows(arg(0, "value")?)),
        "_one_of" => answer(e::one_of(arg(0, "value")?, &names(arg(1, "known")?)?).map(drop)),
        "_window" => answer(e::window(arg(0, "entry")?, a.read(1, "frames", None)?).map(drop)),
        "_check" => answer(checked(arg(0, "m")?).map(drop)),
        "_lacking" => answer(e::lacking(
            &a.read(0, "m", None)?,
            &text(1, "kind")?,
            &a.read::<Vec<String>>(2, "cited", None)?,
            a.read(3, "window", Some(None))?,
        )),
        "_gaps" => got(e::gaps(a.read::<Vec<Window>>(0, "windows", None)?, a.integer(1, "n", None)?)),
        "_inside" => got(e::inside(a.read(0, "role", None)?)),
        "_alike" => answer(e::alike(&text(0, "a")?, &text(1, "b")?)),
        "_blockers" => answer(e::blockers(&a.read(0, "m", None)?)),
        "roles" => {
            let value = arg(0, "manifest")?;
            match value.get("roles") {
                Some(v) => match serde_json::from_value::<Vec<e::Role>>(v.clone()) {
                    Ok(rows) => got(e::roles(rows)),
                    Err(err) => Err(NotAsked(format!("roles: {err}"))),
                },
                None => Ok(Answer::Raises("KeyError")),
            }
        }
        "_unpacked" => answer(e::unpacked(arg(0, "package")?, &a.read(1, "m", None)?)),
        "_json" => answer(e::json(arg(0, "value")?, a.flag(1, "allow_nan", true)?)),
        "_strict" => answer(e::strict(arg(0, "value")?)),
        "_sha" => got(e::sha(text(0, "text")?.as_bytes())),
        "digest" => answer(e::digest(arg(0, "package")?)),
        "save" => match e::prepare_save(arg(0, "manifest")?) {
            Ok((manifest, digest)) => REVISIONS.with_borrow_mut(|ledger| {
                let (recording, edition) = manifest.key();
                let key = (recording.to_owned(), edition.to_owned());
                let revision = e::next_revision(ledger.get(&key), digest);
                let said = got(&revision);
                ledger.insert(key, revision);
                said
            }),
            Err(e) => Ok(Answer::Raises(e.name())),
        },
        "approve" => {
            let key = (text(0, "recording")?, text(1, "edition")?);
            text(2, "digest")?;
            REVISIONS.with_borrow(|ledger| match e::approve(ledger.get(&key), None, "", "", false) {
                Ok(_) => got(()),
                Err(_) => Ok(Answer::Raises("ValueError")),
            })
        }
        // No review or approval is supplied by these calls; there can be no playable candidate.
        "playable" => {
            a.read::<serde_json::Map<String, Value>>(0, "track", None)?;
            got(Option::<Value>::None)
        }
        _ => Err(NotAsked(format!("unknown editions function: {name}"))),
    }
}
