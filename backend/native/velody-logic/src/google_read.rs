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

/// The sender of a message, with the name the message itself gives that address.
pub fn who(message: &Map<String, Value>) -> String {
    let sender = value::said(message, "sender");
    let names = message.get("addressDisplayNames").and_then(Value::as_array);
    let found = names.into_iter().flatten().find(|one| one.get("emailAddress").and_then(Value::as_str) == Some(&sender));
    cr::who(found.and_then(|one| one.get("displayName")?.as_str()).unwrap_or_default(), &sender)
}

/// When a message was written; nothing for what is no time.
pub fn at(message: &Map<String, Value>) -> Result<String> {
    match came(&value::said(message, "date").replace('Z', "+00:00")) {
        Ok(at) => Ok(at.strftime("%Y-%m-%d %H:%M")?),
        Err(Raised::Python("ValueError")) => Ok(String::new()),
        Err(wrong) => Err(wrong),
    }
}
