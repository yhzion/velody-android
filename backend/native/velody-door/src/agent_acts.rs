use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Serialize;
use serde_json::{Map, Value};
use std::path::Path;
use velody_logic::agent_acts::{self as acts, Error, File, Paths};
use velody_logic::py::value as py;

// The isolated judge supplies HOME; the door does not inspect the host filesystem.
fn result(r: Result<impl Serialize, Error>) -> Asked {
    match r {
        Ok(v) => got(v),
        Err(Error::Refused(s)) => Ok(Answer::Says("Refused", s)),
        Err(Error::Value) => Ok(Answer::Raises("ValueError")),
        Err(Error::Key) => Ok(Answer::Raises("KeyError")),
        Err(Error::Index) => Ok(Answer::Raises("IndexError")),
        Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(Answer::Raises("FileNotFoundError")),
        Err(Error::Io(_)) => Ok(Answer::Raises("OSError")),
    }
}
fn key<T: serde::de::DeserializeOwned>(a: &Args, n: usize, name: &str) -> Result<T, NotAsked> {
    a.read(n, name, None)
}
fn clean_input(v: &Value) -> String {
    if v.is_string() || py::int(v).is_some() { if py::truthy(v) { py::str(v) } else { String::new() } } else { String::new() }
}
pub(crate) fn call(name: &str, a: &Args) -> Asked {
    let home = std::env::var_os("HOME").ok_or_else(|| NotAsked("sandbox HOME is missing".into()))?;
    let paths = Paths { home: Path::new(&home), code: Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap_or(Path::new("")) };
    let raw = |i, k| a.arg(i, k, None).ok_or_else(|| NotAsked(format!("missing argument {k}")));
    let seq = |i, k| a.read::<Vec<String>>(i, k, None);
    match name {
        "_clean" | "_words" => {
            let s = clean_input(raw(0, "value")?);
            let what = a.text(1, "what")?;
            let limit = a.integer(2, "limit", None)?;
            if name == "_clean" {
                result(acts::clean(&s, &what, limit, a.flag(3, "lines", false)?, a.flag(4, "script", false)?))
            } else {
                result(acts::words(&s, &what, limit))
            }
        }
        "_place" => result(paths.place(&clean_input(raw(0, "path")?), |p| Ok(p.to_owned()), |_| false)),
        "_paper" => got(acts::paper(&a.text(0, "name")?)),
        "_account" => {
            let given: Map<String, Value> = key(a, 0, "given")?;
            let k = a.text(1, "key")?;
            let unsaid = Value::String("company".into());
            let said = given.get(&k).filter(|v| py::truthy(v)).unwrap_or_else(|| a.arg(2, "unsaid", Some(&unsaid)).unwrap_or(&unsaid));
            result(acts::account(&py::str(said), &k))
        }
        "_tab" => {
            let snapshot = a.read(1, "tabs", Some(None))?;
            result(acts::tab(&a.text(0, "block")?, snapshot.ok_or_else(|| std::io::ErrorKind::NotFound.into())))
        }
        "_size" => got(acts::size(a.number(0, "size")?)),
        "_is" => result(paths.copy_name(&key(a, 0, "file")?)),
        "_texts" => {
            let files: Vec<(String, File)> = key(a, 0, "files")?;
            let room = if a.arg(1, "room", None).is_some() { a.number(1, "room")? } else { f64::INFINITY };
            got(acts::texts(files.iter().map(|(name, f)| (name.clone(), f)), room))
        }
        "_files" => result(paths.files(&key::<Vec<_>>(a, 0, "files")?)),
        "_read" => {
            let act: Map<String, Value> = key(a, 0, "act")?;
            let read: Vec<String> =
                act.get("read").cloned().map(serde_json::from_value).transpose().map_err(|e| NotAsked(e.to_string()))?.unwrap_or_default();
            result(paths.read(&read))
        }
        "_taken" => match raw(0, "busy")? {
            Value::Null => got(acts::taken(None)),
            _ => got(acts::taken(Some(&seq(0, "busy")?))),
        },
        "_asks" => result(paths.asks(&key(a, 0, "act")?)),
        "question" => result(paths.question(&key(a, 0, "act")?)),
        "_ours" => got(paths.ours(Path::new(&a.text(0, "place")?))),
        "_own" => result(paths.own(Path::new(&a.text(0, "place")?))),
        "_programs" => {
            let mut act: Map<String, Value> = key(a.json_keys()?, 0, "act")?;
            let before = act.clone();
            match acts::programs(&mut act) {
                Ok(found) if act == before => got(found),
                Ok(found) => Ok(Answer::After(value(found)?, Map::from_iter([("0".to_owned(), Value::Object(act))]))),
                Err(wrong) => result(Err::<(), _>(wrong)),
            }
        }
        "freeze_mail" => {
            let given: Map<String, Value> = key(a.json_keys()?, 0, "given")?;
            match acts::mail(&given) {
                // its files are copied out of the box, which the judge has not
                Ok(_) if given.get("files").is_some_and(py::truthy) => Err(NotAsked("files of a box".to_owned())),
                Ok(mail) => {
                    let mut frozen = value(mail)?;
                    frozen["files"] = Value::Array(Vec::new());
                    got(frozen)
                }
                Err(wrong) => result(Err::<(), _>(wrong)),
            }
        }
        "freeze_telegram" => {
            let given: Map<String, Value> = key(a.json_keys()?, 0, "given")?;
            match acts::telegram(&given) {
                Ok(_) if given.get("files").is_some_and(py::truthy) => Err(NotAsked("files of a box".to_owned())),
                Ok(body) => got(serde_json::json!({"body": body, "files": []})),
                Err(wrong) => result(Err::<(), _>(wrong)),
            }
        }
        "freeze_command" => result(acts::command(&key(a.json_keys()?, 0, "given")?)),
        "freeze_tab_new" => result(acts::tab_new(&key(a.json_keys()?, 0, "given")?)),
        "freeze_web" => result(acts::web(&key(a.json_keys()?, 0, "given")?)),
        "freeze_choose" => result(acts::choose(&key(a.json_keys()?, 0, "given")?)),
        _ => Err(NotAsked(format!("unknown agent_acts function: {name}"))),
    }
}
