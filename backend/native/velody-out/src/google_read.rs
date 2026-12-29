//! The boss's mail at Google, to be read, through the connector of his Claude account, from `backend/google_read.py`. What changes
//! it is in `mail`, on his press; what stands in his calendar there is read in `calendar`. Nothing that is read is written down
//! here. The search in Google's words and who and when of a message are `velody_logic::google_read`.

use crate::calendar::{Connector, Error};
use serde_json::{Map, Value, json};
use velody_logic::company_read::{BODY_CHARS, OF_GMAIL};
use velody_logic::google_read as rules;
use velody_logic::private_read::{Search, Where};
use velody_logic::py::{raised::Raised, re::Flags, re::Re, text, value};

const NO_SUCH_MAIL: &str = "그런 메일이 없다";

fn raised(why: Raised) -> Error {
    match why {
        Raised::Python(kind) | Raised::Ours(kind, _) => Error::Failed(kind),
        Raised::Pattern(_) => Error::Failed("error"),
    }
}

fn none() -> Error {
    Error::Unread(NO_SUCH_MAIL.to_owned())
}

/// What is asked for once, and its parts.
async fn one<C: Connector>(connector: &C, tool: &str, input: Value) -> Result<Vec<Map<String, Value>>, Error> {
    let mut answers = connector.ask(&format!("{OF_GMAIL}{tool}"), vec![input]).await?;
    let parts = answers.pop().filter(|_| answers.is_empty());
    parts.ok_or(Error::Failed("ValueError"))
}

/// `map.get(key) or ""`, whatever stands there.
fn or_empty(map: &Map<String, Value>, key: &str) -> Value {
    map.get(key).filter(|said| value::truthy(said)).cloned().unwrap_or_else(|| "".into())
}

fn object(said: &Value) -> Result<&Map<String, Value>, Error> {
    said.as_object().ok_or(Error::Failed("AttributeError"))
}

/// The list at `key`, empty when nothing stands there.
fn list<'v>(map: &'v Map<String, Value>, key: &str) -> Result<&'v [Value], Error> {
    match map.get(key).filter(|said| value::truthy(said)) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(Error::Failed("TypeError")),
    }
}

/// `list(map.get(key) or ())`, at most the first 20: of words their letters, of a mapping its keys.
fn listed(map: &Map<String, Value>, key: &str) -> Result<Vec<Value>, Error> {
    Ok(match map.get(key).filter(|said| value::truthy(said)) {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().take(20).cloned().collect(),
        Some(Value::String(words)) => words.chars().take(20).map(|letter| letter.to_string().into()).collect(),
        Some(Value::Object(map)) => map.keys().take(20).map(|key| key.as_str().into()).collect(),
        Some(_) => return Err(Error::Failed("TypeError")),
    })
}

/// The threads that fit, the newest first, as the company's mails are told.
pub async fn mails<C: Connector>(connector: &C, asked: &Search) -> Result<Value, Error> {
    let query = rules::gmail(asked).map_err(raised)?;
    let input = json!({"query": query, "pageSize": asked.max.min(50), "view": "THREAD_VIEW_MINIMAL"});
    let parts = one(connector, "search_threads", input).await?;
    let page = parts.iter().find(|part| part.contains_key("threads"));
    let mut found = Vec::new();
    for thread in page.map_or(Ok(&[][..]), |page| list(page, "threads"))? {
        let thread = object(thread)?;
        let said = list(thread, "messages")?;
        let (Some(first), Some(last)) = (said.first(), said.last()) else { continue };
        let (first, last) = (object(first)?, object(last)?);
        let mut unread = false;
        for one in said {
            let labels = object(one)?.get("labelIds").filter(|labels| value::truthy(labels));
            unread |= match labels {
                None => false,
                Some(Value::Array(labels)) => labels.iter().any(|label| label == "UNREAD"),
                Some(Value::String(labels)) => labels.contains("UNREAD"),
                Some(Value::Object(labels)) => labels.contains_key("UNREAD"),
                Some(_) => return Err(Error::Failed("TypeError")),
            };
        }
        let snippet = value::said(last, "snippet");
        found.push(json!({
            "id": value::said(thread, "id"),
            "subject": or_empty(first, "subject"),
            "from": rules::who(last).map_err(raised)?,
            "at": rules::at(last).map_err(raised)?,
            "unread": unread,
            "begins": text::slice_chars(&text::split(&snippet).join(" "), None, Some(300)),
        }));
    }
    let looked_in = match asked.place {
        Where::Inbox => "the inbox",
        Where::Sent => "the sent mails",
        Where::All => "all mail but spam and trash",
    };
    let more = page.and_then(|page| page.get("nextPageToken")).is_some_and(value::truthy);
    Ok(json!({"mails": found, "more": more, "looked_in": looked_in}))
}

/// One thread: the text of its messages, the newest first, bounded, and of what is attached the names.
pub async fn mail<C: Connector>(connector: &C, id: &str) -> Result<Value, Error> {
    let shaped = Re::new(r"[0-9A-Za-z]+", Flags::EMPTY).map_err(|_why| Error::Failed("error"))?;
    if shaped.fullmatch(id).map_err(|_why| Error::Failed("error"))?.is_none() {
        return Err(none());
    }
    let parts = one(connector, "get_thread", json!({"threadId": id, "messageFormat": "PLAIN_TEXT"})).await?;
    let thread = parts.iter().find(|part| part.get("messages").is_some_and(value::truthy)).ok_or_else(none)?;
    let said = list(thread, "messages")?.iter().map(object).collect::<Result<Vec<_>, _>>()?;
    let (Some(first), Some(last)) = (said.first(), said.last()) else { return Err(none()) };
    let mut told = Vec::new();
    for one in said.iter().rev() {
        let body = ["plaintextBody", "snippet"].iter().find_map(|key| one.get(*key).filter(|said| value::truthy(said)));
        let body = body.map(value::str).unwrap_or_default();
        told.push(format!("{} ({}):\n{body}", rules::who(one).map_err(raised)?, rules::at(one).map_err(raised)?));
    }
    let written = told.join("\n\n");
    let mut names = Vec::new();
    for part in &said {
        for one in list(part, "attachments")? {
            names.push(or_empty(object(one)?, "filename"));
        }
    }
    let mut short = text::slice_chars(&written, None, i64::try_from(BODY_CHARS).ok());
    if short.len() < written.len() {
        short.push_str(" [...]");
    }
    let mut mail = json!({
        "id": id,
        "subject": or_empty(first, "subject"),
        "from": rules::who(last).map_err(raised)?,
        "to": listed(last, "toRecipients")?,
        "cc": listed(last, "ccRecipients")?,
        "at": rules::at(last).map_err(raised)?,
        "text": short,
    });
    if !names.is_empty()
        && let Some(mail) = mail.as_object_mut()
    {
        mail.insert("attachments".to_owned(), names.into());
    }
    Ok(mail)
}
