//! What is read at Graph: his calendar and his mail, with GET and a token.

use super::sign_in::{AGENT, PLAIN, json_of, query};
use super::{AWAY, Error, ID, Microsoft, Scope, pattern, shape};
use crate::net::{self, Decode, Headers, HttpReq, HttpValue, OutError, ReadMode, Redirects};
use percent_encoding::{AsciiSet, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::ops::ControlFlow;
use std::sync::LazyLock;
use std::time::Duration;
use velody_logic::company_read::{BODY_CHARS, plain, seoul, who};
use velody_logic::private_read::{Search, Where};
use velody_logic::py::{
    date::{Date, DateTime},
    re::{Flags, Re, ReError},
    text, value,
};

pub(super) const GRAPH: &str = "https://graph.microsoft.com";
const TIMEOUT_S: f64 = 8.0;
const MOST_BYTES: usize = 20 << 20;
const PAGES: usize = 20;
/// How long to wait, in all, when Graph asks for it: for mail, and for the calendar, which he waits for.
const PATIENCE_S: f64 = 30.0;
const CALENDAR_PATIENCE_S: f64 = 3.0;
/// `quote` with `safe='$'`, which the names of Graph's options begin with.
const OPTIONS: &AsciiSet = &PLAIN.remove(b'$');

/// One mail as a search tells of it.
#[derive(Debug, Deserialize, Serialize)]
pub struct Letter {
    pub id: String,
    /// A text; whatever else the account has there is handed on as it is.
    pub subject: Value,
    pub from: Value,
    pub at: String,
    pub unread: bool,
    pub attachments: bool,
    pub begins: String,
}

/// The mails that fit, newest first.
#[derive(Debug, Deserialize, Serialize)]
pub struct Mails {
    pub mails: Vec<Letter>,
    pub more: bool,
    pub looked_in: String,
}

/// One mail: its text, bounded, and of what is attached the names.
#[derive(Debug, Deserialize, Serialize)]
pub struct Mail {
    pub id: String,
    pub subject: Value,
    pub from: Value,
    pub to: Vec<Value>,
    pub cc: Vec<Value>,
    pub at: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Value>,
}

/// `map.get(key) or ""`, whatever stands there.
fn or_empty(map: &Map<String, Value>, key: &str) -> Value {
    map.get(key).filter(|said| value::truthy(said)).cloned().unwrap_or_else(|| json!(""))
}

/// The object at `key`, none when nothing stands there.
fn object<'v>(map: &'v Map<String, Value>, key: &str) -> Result<Option<&'v Map<String, Value>>, Error> {
    map.get(key).filter(|said| value::truthy(said)).map(|said| said.as_object().ok_or_else(shape)).transpose()
}

/// The list at `key`, empty when nothing stands there.
fn list<'v>(map: &'v Map<String, Value>, key: &str) -> Result<&'v [Value], Error> {
    match map.get(key).filter(|said| value::truthy(said)) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(shape()),
    }
}

/// A sender or receiver as it is told.
fn whom(one: Option<&Value>) -> Result<Value, Error> {
    let none = Map::new();
    let one = match one.filter(|one| value::truthy(one)) {
        Some(one) => one.as_object().ok_or_else(shape)?,
        None => &none,
    };
    let email = object(one, "emailAddress")?.unwrap_or(&none);
    let address = match email.get("address").filter(|address| value::truthy(address)) {
        Some(address) => address.as_str().ok_or_else(shape)?,
        None => "",
    };
    let name = email.get("name").filter(|name| value::truthy(name));
    Ok(match name {
        // A name that is no text is told as it is when nothing stands beside it.
        Some(name) if !name.is_string() && who("", address).is_empty() => name.clone(),
        _ => json!(who(&name.map(value::str).unwrap_or_default(), address)),
    })
}

/// When a mail has come, as his clock has it.
fn came(mail: &Map<String, Value>) -> Result<DateTime, Error> {
    let written = mail.get("receivedDateTime").and_then(Value::as_str).ok_or_else(shape)?;
    velody_logic::microsoft::at(written).map_err(|_why| shape())
}

fn minute(at: DateTime) -> Result<String, Error> {
    at.strftime("%Y-%m-%d %H:%M").map_err(|_why| shape())
}

/// Whether urllib can send this address as it is written; `url` would quietly quote what it refuses.
fn sendable(url: &str) -> bool {
    let bare = url.split_once('#').map_or(url, |(bare, _)| bare);
    bare.bytes().all(|byte| byte.is_ascii_graphic())
}

impl Microsoft {
    /// `scope`: what of his this is. `path`: below the first version of Graph, or the whole address of a next page. `patience`:
    /// how long to wait, in all, when Graph asks for it.
    async fn get(&self, scope: Scope, path: &str, asked: &[(&str, &str)], prefer: &str, mut patience: f64) -> Result<Value, Error> {
        let url = if path.contains("://") { path.to_owned() } else { format!("{GRAPH}/v1.0{path}?{}", query(asked, OPTIONS)) };
        if !url.strip_prefix(GRAPH).is_some_and(|below| below.starts_with('/')) {
            tracing::warn!("led away from Graph");
            return Err(Error::Trouble(AWAY));
        }
        // urllib sends it without the space around it.
        let url = text::strip(&url);
        let mut refused: Option<String> = None;
        loop {
            let before = refused.clone().unwrap_or_default();
            let token = self.owned(move |inner| async move { inner.token(scope, &before).await }).await?;
            let mut headers = Headers::default();
            headers.set("Authorization", format!("Bearer {}", token.expose_secret()));
            headers.set("Accept", "application/json");
            headers.set("User-Agent", AGENT);
            if !prefer.is_empty() {
                headers.set("Prefer", prefer);
            }
            if !sendable(url) {
                tracing::warn!("graph: an address that cannot be sent");
                return Err(Error::Trouble(AWAY));
            }
            let request = HttpReq {
                url: url.into(),
                headers,
                timeout_s: TIMEOUT_S,
                max_bytes: Some(MOST_BYTES),
                redirects: Redirects::None,
                read_mode: ReadMode::Bounded,
                decode: Decode::Raw,
                error_body: false,
                ..HttpReq::default()
            };
            let (status, after) = match net::http(request).await {
                Ok(answer) => {
                    let HttpValue::Raw(body) = answer.value else { return Err(Error::Trouble(AWAY)) };
                    return json_of(&body).map_err(|_why| {
                        tracing::warn!("graph: the answer is no JSON");
                        Error::Trouble(AWAY)
                    });
                }
                Err(OutError::HttpStatus { status, retry_after, .. }) => (status, retry_after),
                Err(why) => {
                    tracing::warn!("graph: {}", why.kind());
                    return Err(Error::Trouble(AWAY));
                }
            };
            if status == 401 {
                if refused.is_none() {
                    refused = Some(token.expose_secret().to_owned());
                    continue;
                }
                self.owned(move |inner| async move { inner.is_over(token.expose_secret()).await }).await?;
                return Err(Error::Shut(super::SIGNED_OUT));
            }
            let seconds = after.unwrap_or(2.0);
            if matches!(status, 429 | 503 | 504) && seconds <= patience {
                patience -= seconds.max(0.5);
                // What is no time to wait ends it, as a negative one cannot come from digits.
                tokio::time::sleep(Duration::try_from_secs_f64(seconds).map_err(|_why| Error::Trouble(AWAY))?).await;
                continue;
            }
            tracing::warn!("graph: HTTP {status}");
            return Err(Error::Trouble(match status {
                403 => "회사 마이크로소프트 계정이 이것을 읽도록 허락하지 않는다",
                404 => "그런 것이 회사 마이크로소프트 계정에 없다",
                429 => "마이크로소프트가 잠시 뒤에 다시 물어보라고 한다. 몇 분 뒤에 다시 읽을 수 있다",
                _ => AWAY,
            }));
        }
    }

    /// Everything on all pages, until `take` has enough; what is too much to be read whole is a failure and no smaller answer.
    async fn all(
        &self,
        scope: Scope,
        path: &str,
        asked: &[(&str, &str)],
        prefer: &str,
        patience: f64,
        mut take: impl FnMut(&Value) -> Result<ControlFlow<()>, Error> + Send,
    ) -> Result<(), Error> {
        let mut next = path.to_owned();
        for _ in 0..PAGES {
            let page = self.get(scope, &next, asked, prefer, patience).await?;
            let page = page.as_object().ok_or_else(shape)?;
            for item in list(page, "value")? {
                if take(item)?.is_break() {
                    return Ok(());
                }
            }
            match page.get("@odata.nextLink").filter(|link| value::truthy(link)) {
                Some(Value::String(link)) => link.clone_into(&mut next),
                // Python looks for "://" among the items of a list or the keys of an object, and writes either into the address as
                // it prints it.
                Some(link @ Value::Array(items)) if !items.iter().any(|item| item == "://") => next = value::str(link),
                Some(link @ Value::Object(keys)) if !keys.contains_key("://") => next = value::str(link),
                Some(_) => return Err(shape()),
                None => return Ok(()),
            }
        }
        tracing::warn!("more than {PAGES} pages");
        Err(Error::Trouble(AWAY))
    }

    /// The entries of his calendar that touch this time, as `company_read.events` gives them. Both times are of his clock.
    pub async fn events(&self, first: DateTime, last: DateTime) -> Result<Vec<Map<String, Value>>, Error> {
        let zone = seoul().map_err(|_why| shape())?;
        let stamp = |at: DateTime| at.in_zone(&zone).map(DateTime::isoformat).map_err(|_why| shape());
        let (first, last) = (stamp(first)?, stamp(last)?);
        let asked = [
            ("startDateTime", first.as_str()),
            ("endDateTime", &last),
            ("$top", "100"),
            ("$orderby", "start/dateTime"),
            ("$select", "subject,start,end,isAllDay,isCancelled,sensitivity,location"),
        ];
        let mut found = Vec::new();
        let take = |event: &Value| {
            let event = event.as_object().ok_or_else(shape)?;
            if !event.get("isCancelled").is_some_and(value::truthy) {
                let location = object(event, "location")?.map(|location| or_empty(location, "displayName"));
                let private = event.get("sensitivity").and_then(Value::as_str) != Some("normal");
                let mut event = event.clone();
                event.insert("location".into(), location.unwrap_or_else(|| json!("")));
                event.insert("private".into(), json!(private));
                found.push(event);
            }
            Ok(ControlFlow::Continue(()))
        };
        let prefer = "outlook.timezone=\"Asia/Seoul\"";
        self.all(Scope::Calendar, "/me/calendarView", &asked, prefer, CALENDAR_PATIENCE_S, take).await?;
        Ok(found)
    }

    /// The ids of the folders nobody means when he says all of his mail.
    async fn unwanted(&self) -> Result<Vec<Value>, Error> {
        let mut shut = Vec::new();
        for folder in ["junkemail", "deleteditems"] {
            let said = self.get(Scope::Mail, &format!("/me/mailFolders/{folder}"), &[("$select", "id")], "", PATIENCE_S).await?;
            let id = said.as_object().ok_or_else(shape)?.get("id").cloned().unwrap_or_default();
            if id.is_array() || id.is_object() {
                return Err(shape());
            }
            shut.push(id);
        }
        Ok(shut)
    }

    /// The mails that fit, as `company_read.mails` gives them.
    pub async fn mails(&self, asked: &Search) -> Result<Mails, Error> {
        let marks: Vec<String> = [("", &asked.words), ("from:", &asked.from), ("to:", &asked.to), ("subject:", &asked.subject)]
            .into_iter()
            .flat_map(|(mark, words)| words.iter().map(move |word| format!("{mark}{word}")))
            .collect();
        let select = "id,subject,from,receivedDateTime,isRead,isDraft,hasAttachments,bodyPreview,parentFolderId";
        let mut options = vec![("$top", "50".to_owned()), ("$select", select.to_owned())];
        if marks.is_empty() {
            let utc = |at: DateTime| velody_logic::microsoft::utc(at).map_err(|_why| shape());
            let since = match asked.since {
                Some(since) => since,
                None => Date::new(1990, 1, 1)
                    .and_then(|day| DateTime::midnight(day).in_zone(&seoul().map_err(|_why| velody_logic::py::date::DateError::Os)?))
                    .map_err(|_why| shape())?,
            };
            let mut tests = vec![format!("receivedDateTime ge {}", utc(since)?)];
            if let Some(until) = asked.until {
                tests.push(format!("receivedDateTime lt {}", utc(until)?));
            }
            tests.extend(asked.unread.then(|| "isRead eq false".to_owned()));
            tests.extend(asked.attachments.then(|| "hasAttachments eq true".to_owned()));
            options.push(("$filter", tests.join(" and ")));
            options.push(("$orderby", "receivedDateTime desc".to_owned()));
        } else {
            // It goes together with no filter and no order of ours; its days may be those of another zone.
            let mut terms = marks;
            for (sign, at, by) in [(">=", asked.since, -1), ("<=", asked.until, 1)] {
                if let Some(at) = at {
                    let day = at.add_days(by).and_then(|at| at.strftime("%Y-%m-%d")).map_err(|_why| shape())?;
                    terms.push(format!("received{sign}{day}"));
                }
            }
            options.push(("$search", format!("\"{}\"", terms.join(" AND "))));
        }
        let shut = if asked.place == Where::All { self.unwanted().await? } else { Vec::new() };
        let (folder, looked_in) = match asked.place {
            Where::Inbox => ("/me/mailFolders/inbox/messages", "the inbox"),
            Where::Sent => ("/me/mailFolders/sentitems/messages", "the sent mails"),
            Where::All => ("/me/messages", "all folders but deleted and junk mail"),
        };
        let options: Vec<(&str, &str)> = options.iter().map(|(key, word)| (*key, word.as_str())).collect();
        let (mut mails, mut more) = (Vec::new(), false);
        let take = |mail: &Value| {
            let mail = mail.as_object().ok_or_else(shape)?;
            let at = came(mail)?;
            let yes = |key: &str| mail.get(key).is_some_and(value::truthy);
            if yes("isDraft") {
                return Ok(ControlFlow::Continue(()));
            }
            let parent = mail.get("parentFolderId").unwrap_or(&Value::Null);
            if parent.is_array() || parent.is_object() {
                return Err(shape());
            }
            let moment = |at: DateTime| at.timestamp().map_err(|_why| shape());
            let when = moment(at)?;
            if shut.contains(parent)
                || asked.since.map(moment).transpose()?.is_some_and(|since| when < since)
                || asked.until.map(moment).transpose()?.is_some_and(|until| when >= until)
                || asked.unread && yes("isRead")
                || asked.attachments && !yes("hasAttachments")
            {
                return Ok(ControlFlow::Continue(()));
            }
            if usize::try_from(asked.max).is_ok_and(|max| mails.len() == max) {
                more = true;
                return Ok(ControlFlow::Break(()));
            }
            let id = mail.get("id").and_then(Value::as_str).ok_or_else(shape)?;
            let preview = or_empty(mail, "bodyPreview");
            let preview = text::split(preview.as_str().ok_or_else(shape)?).join(" ");
            mails.push(Letter {
                id: format!("{ID}{id}"),
                subject: or_empty(mail, "subject"),
                from: whom(mail.get("from"))?,
                at: minute(at)?,
                unread: mail.get("isRead") == Some(&Value::Bool(false)),
                attachments: mail.get("hasAttachments") == Some(&Value::Bool(true)),
                begins: text::slice_chars(&preview, None, Some(300)),
            });
            Ok(ControlFlow::Continue(()))
        };
        self.all(Scope::Mail, folder, &options, "", PATIENCE_S, take).await?;
        Ok(Mails { mails, more, looked_in: looked_in.to_owned() })
    }

    /// One mail, as `company_read.mail` gives it.
    pub async fn mail(&self, id: &str) -> Result<Mail, Error> {
        static PLACE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"[A-Za-z0-9+/=_-]+", Flags::EMPTY));
        let unknown = || Error::Trouble("그런 메일이 없다");
        let rest = id.strip_prefix(ID).ok_or_else(unknown)?;
        if pattern(&PLACE)?.fullmatch(rest).map_err(|_why| shape())?.is_none() {
            return Err(unknown());
        }
        let place = format!("/me/messages/{}", utf8_percent_encode(rest, PLAIN));
        let asked = [("$select", "subject,from,toRecipients,ccRecipients,receivedDateTime,hasAttachments,body")];
        let said = self.get(Scope::Mail, &place, &asked, "outlook.body-content-type=\"text\"", PATIENCE_S).await?;
        let said = said.as_object().ok_or_else(shape)?;
        let none = Map::new();
        let body = object(said, "body")?.unwrap_or(&none);
        let content = or_empty(body, "content");
        // A page is read before the attachments are asked for; a text that is none is only found out after.
        let written = || content.as_str().ok_or_else(shape);
        let page = match body.get("contentType").and_then(Value::as_str) {
            Some("html") => Some(plain(written()?).map_err(|_why| shape())?),
            _ => None,
        };
        let mut attachments = Vec::new();
        if said.get("hasAttachments").is_some_and(value::truthy) {
            let take = |one: &Value| {
                let one = one.as_object().ok_or_else(shape)?;
                if !one.get("isInline").is_some_and(value::truthy) {
                    attachments.push(or_empty(one, "name"));
                }
                Ok(ControlFlow::Continue(()))
            };
            self.all(Scope::Mail, &format!("{place}/attachments"), &[("$select", "name,isInline")], "", PATIENCE_S, take).await?;
        }
        let mut text = match page {
            Some(page) => page,
            None => written()?.to_owned(),
        };
        if let Some((cut, _)) = text.char_indices().nth(BODY_CHARS) {
            text.truncate(cut);
            text.push_str(" [...]");
        }
        let whom_all = |key: &str| list(said, key)?.iter().take(20).map(|one| whom(Some(one))).collect::<Result<Vec<_>, _>>();
        Ok(Mail {
            id: id.to_owned(),
            subject: or_empty(said, "subject"),
            from: whom(said.get("from"))?,
            to: whom_all("toRecipients")?,
            cc: whom_all("ccRecipients")?,
            at: minute(came(said)?)?,
            text,
            attachments,
        })
    }
}
