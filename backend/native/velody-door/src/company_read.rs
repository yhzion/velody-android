use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::helpers::{answer, map, raw, timestamp};
use serde_json::Value;
use std::collections::BTreeSet;
use velody_logic::company_read::{self as cr, Found, Of, Stamp, State};
use velody_logic::py::{text, value};

fn of(args: &Args, place: usize) -> Result<Option<Of>, NotAsked> {
    let server = Value::String("claude.ai Microsoft 365".to_owned());
    match args.arg(place, "of", Some(&server)) {
        Some(Value::String(name)) => Ok(Of::from_server(name)),
        _ => Err(NotAsked("a connector is named by a text".to_owned())),
    }
}

fn texts(content: &Value) -> Result<Vec<&str>, NotAsked> {
    let text = |part: &'_ Value| -> Result<(), NotAsked> {
        let part = part.as_object().ok_or_else(|| NotAsked("a part is an object".to_owned()))?;
        match part.get("text") {
            Some(said) if !said.is_string() && value::truthy(said) => Err(NotAsked("the text of a part is a text".to_owned())),
            _ => Ok(()),
        }
    };
    match content {
        Value::String(said) => Ok(vec![said]),
        Value::Null => Ok(Vec::new()),
        Value::Array(parts) => {
            parts.iter().try_for_each(text)?;
            Ok(parts.iter().map(|part| part.get("text").and_then(Value::as_str).unwrap_or_default()).collect())
        }
        _ => Err(NotAsked("content is a text or parts".to_owned())),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "why" => {
            let state = args.arg(1, "state", None).and_then(Value::as_str).and_then(State::read);
            match of(args, 0)? {
                Some(of) => got(cr::why(of, state)),
                None => Ok(Answer::Raises("KeyError")),
            }
        }
        "moment" => answer(cr::moment(args.number(0, "at")?)),
        // The exception itself, as `repr` writes it.
        "Unread" => {
            let state = args.arg(0, "state", None).and_then(Value::as_str).and_then(State::read);
            let until = if args.arg(1, "until", None).is_some() { args.number(1, "until")? } else { 0.0 };
            let words = if args.arg(3, "text", None).is_some() { args.text(3, "text")? } else { String::new() };
            answer(
                cr::unread(state, until, of(args, 2)?, &words, timestamp(args)?).map(|words| format!("Unread({})", text::repr_str(&words))),
            )
        }
        "_shut" => got(cr::shut(&args.text(0, "tool")?, &BTreeSet::new())),
        "_parts" => got(cr::parts(texts(raw(args, 0, "content")?)?)),
        "here" => answer(cr::here(&args.json_keys()?.read::<Stamp>(0, "at", None)?)),
        "_iso" => answer(cr::iso(args.read(0, "at", None)?)),
        "_at" => match map(args, 0, "mail")?.get("receivedDateTime") {
            Some(Value::String(written)) => answer(cr::came(written)),
            _ => Err(NotAsked("a mail says when it came".to_owned())),
        },
        "_fits" => answer(cr::fits(&args.json_keys()?.read::<Found>(0, "mail", None)?, &args.read(1, "asked", None)?)),
        "who" => {
            let part = |place, key| args.read::<Option<String>>(place, key, Some(None));
            got(cr::who(&part(0, "name")?.unwrap_or_default(), &part(1, "address")?.unwrap_or_default()))
        }
        "plain" => answer(cr::plain(&args.text(0, "page")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
