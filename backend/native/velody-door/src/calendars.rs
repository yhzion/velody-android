use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Map, Value};
use velody_logic::calendars::{self, Fault, Marks};
use velody_logic::py::value as py_value;

fn said<T: serde::Serialize>(done: Result<T, Fault>) -> Asked {
    match done {
        Ok(of) => got(of),
        Err(Fault::Refused(words)) => Ok(Answer::Says("Refused", words)),
        Err(Fault::Python(wrong)) => Ok(Answer::Raises(wrong.py_name())),
    }
}

fn arg<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

fn object<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Map<String, Value>, NotAsked> {
    arg(args.json_keys()?, place, name)?.as_object().ok_or_else(|| NotAsked(format!("{name} is no object")))
}

/// `c7` or `g12`: a mark that Python may have given to an entry in an earlier call.
fn may_be_given(mark: &Value) -> bool {
    let mark = py_value::str(mark);
    let mark = mark.trim();
    mark.strip_prefix(['c', 'g']).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_ms" => got(calendars::ms(args.read(0, "at", None)?)),
        "_go" => got(calendars::go(args.read(0, "at", None)?)),
        "stamp" => got(calendars::stamp(args.read(0, "at", None)?)),
        "_own" => said(calendars::own(object(args, 0, "event")?)),
        "told" => said(calendars::told(object(args, 0, "event")?)),
        "at_of" => said(calendars::at_of(object(args, 0, "event")?, &args.text(1, "key")?)),
        "when" => said(calendars::when(Some(arg(args, 0, "value")?), &args.text(1, "what")?)),
        "span" => {
            let whole = match args.arg(2, "whole", None) {
                Some(Value::Bool(whole)) => Some(*whole),
                Some(Value::Null) | None => None,
                Some(_) => return Err(NotAsked("whole is neither yes nor no".to_owned())),
            };
            said(calendars::span(object(args, 0, "given")?, &args.text(1, "what")?, whole))
        }
        "told_at" => {
            let whole = args.arg(2, "whole", None).is_some_and(py_value::truthy);
            said(calendars::told_at(args.read(0, "begins", None)?, args.read(1, "ends", None)?, whole))
        }
        "entry" => {
            let mark = arg(args, 0, "mark")?;
            if may_be_given(mark) {
                return Err(NotAsked("the table of marks is what earlier calls have made it".to_owned()));
            }
            said(Marks::default().entry(Some(mark)).map(|named| &named.id))
        }
        "_mark" => Err(NotAsked("the answer counts the marks of earlier calls".to_owned())),
        "readable" | "entries" | "busy" | "_raw" | "put" | "change" | "rid" => Err(NotAsked("reaches the connectors".to_owned())),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
