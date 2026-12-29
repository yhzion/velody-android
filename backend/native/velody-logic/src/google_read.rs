//! The boss's mail at Google, from `backend/google_read.py`: the search in Google's words, and who and when of a message.

use crate::company_read::{self as cr, came};
use crate::private_read::{Search, Where};
use crate::py::{
    num,
    raised::{Raised, Result},
    value,
};
use serde_json::{Map, Value};

/// The search of `private_read::search` as Gmail understands it. Its days are given to the second, so they are the same as at Microsoft.
pub fn gmail(asked: &Search) -> Result<String> {
    let mut marks = Vec::new();
    for (mark, words) in [("", &asked.words), ("from:", &asked.from), ("to:", &asked.to), ("subject:", &asked.subject)] {
        marks.extend(words.iter().map(|word| format!("{mark}{word}")));
    }
    for (mark, at) in [("after", asked.since), ("before", asked.until)] {
        if let Some(at) = at {
            let seconds = num::trunc(at.timestamp()?).map_err(|_unfit| Raised::Python("ValueError"))?;
            marks.push(format!("{mark}:{seconds}"));
        }
    }
    for (wanted, mark) in [(asked.unread, "is:unread"), (asked.attachments, "has:attachment")] {
        if wanted {
            marks.push(mark.to_owned());
        }
    }
    match asked.place {
        Where::Inbox => marks.push("in:inbox".to_owned()),
        Where::Sent => marks.push("in:sent".to_owned()),
        Where::All => {}
    }
    Ok(marks.join(" "))
}

/// The sender of a message, with the name the message itself gives that address. A list of names that is no list of
/// mappings is what Python falls over, unless the sender is found before it does.
pub fn who(message: &Map<String, Value>) -> Result<String> {
    let sender = value::said(message, "sender");
    let names = match message.get("addressDisplayNames").filter(|names| value::truthy(names)) {
        None => &[][..],
        Some(Value::Array(names)) => names,
        Some(Value::String(_) | Value::Object(_)) => return Err(Raised::Python("AttributeError")),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(Raised::Python("TypeError")),
    };
    let mut name = None;
    for one in names {
        let one = one.as_object().ok_or(Raised::Python("AttributeError"))?;
        if one.get("emailAddress").and_then(Value::as_str) == Some(&sender) {
            name = one.get("displayName").filter(|name| value::truthy(name));
            break;
        }
    }
    Ok(cr::who(&name.map(value::str).unwrap_or_default(), &sender))
}

/// When a message was written; nothing for what is no time.
pub fn at(message: &Map<String, Value>) -> Result<String> {
    match came(&value::said(message, "date").replace('Z', "+00:00")) {
        Ok(at) => Ok(at.strftime("%Y-%m-%d %H:%M")?),
        Err(Raised::Python("ValueError")) => Ok(String::new()),
        Err(wrong) => Err(wrong),
    }
}
