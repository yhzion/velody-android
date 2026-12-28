//! What leaves for somebody else after his press: a mail, a message to his Telegram.

use super::files::{self, field, list_field, text_field};
use super::{Acts, Done, Error, Places, done, said, sure};
use crate::calendar::Connector;
use crate::mail::Letter;
use crate::net::{self, Attachment, Decode, HttpReq, Method, OutError, ReadMode, SmtpReq};
use crate::queue::uuid4_hex;
use crate::reach;
use crate::run::StdinSpec;
use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use velody_logic::mails::Account;
use velody_logic::py::{
    re::{Flags, Re},
    value,
};

/// What his login shell sets and a service does not know.
async fn login_env<const N: usize>(names: [&str; N]) -> Result<[Option<String>; N], Error> {
    let script = "for n in \"$@\"; do printf \"%s\\0\" \"${!n}\"; done";
    let mut argv: Vec<OsString> = ["bash", "-lc", script, "-"].map(OsString::from).into();
    argv.extend(names.map(OsString::from));
    let ran =
        reach::captured(argv, StdinSpec::Null, Duration::from_secs(20)).await.map_err(|why| Error::Failed(reach::child_failed(&why)))?;
    let out = String::from_utf8(reach::bytes(ran.stdout)).map_err(|_why| Error::Failed("UnicodeDecodeError"))?;
    let out = out.replace("\r\n", "\n").replace('\r', "\n");
    let mut values = out.split('\0');
    Ok(names.map(|_| values.next().map(str::to_owned)))
}

/// The addresses of one field of a frozen mail.
fn people(act: &Value, key: &str) -> Result<Vec<String>, Error> {
    list_field(act, key).map_err(Error::from)?.iter().map(|one| one.as_str().map(str::to_owned).ok_or(Error::Failed("TypeError"))).collect()
}

pub(super) async fn mail<C: Connector>(acts: &Acts<C>, act: &Value, folder: &Path) -> Result<Done, Error> {
    let files = list_field(act, "files").map_err(Error::from)?;
    let part = |key| field(act, key).map_err(Error::from);
    // a connector takes no files
    if files.is_empty() {
        let account = if part("from")? == "company" { Account::Company } else { Account::Google };
        let letter = Letter { to: part("to")?, cc: part("cc")?, bcc: part("bcc")?, subject: part("subject")?, body: part("body")? };
        sure(acts.mails.send(account, letter).await)?;
        return done("보냈다");
    }
    // from his Gmail by the line it has sent by so far
    let [Some(user), Some(password)] = login_env(["CLAUDE_SMTP_USER", "CLAUDE_SMTP_PASSWORD"]).await? else {
        return Err(Error::Failed("KeyError"));
    };
    let body = text_field(act, "body").map_err(Error::from)?;
    // as `set_content` writes it: each line ended, by a new line alone
    let mut lines = body.replace("\r\n", "\n").replace('\r', "\n");
    if !lines.ends_with('\n') {
        lines.push('\n');
    }
    let message_id = format!("<{}@velody>", text_field(act, "id").map_err(Error::from)?);
    let mut attachments = Vec::with_capacity(files.len());
    for file in files {
        let (frozen, folder) = (file.clone(), folder.to_path_buf());
        let data = super::aside(move || Ok(fs::read(files::frozen(&frozen, &folder)?)?)).await?;
        attachments.push(Attachment { name: said(file, "name")?, data });
    }
    let refused = net::smtp_send(SmtpReq {
        host: "smtp.gmail.com".to_owned(),
        port: 587,
        from: user.clone(),
        user: user.into(),
        password: password.into(),
        to: people(act, "to")?,
        cc: people(act, "cc")?,
        bcc: people(act, "bcc")?,
        subject: text_field(act, "subject").map_err(Error::from)?.to_owned(),
        body: lines,
        message_id,
        attachments,
        timeout_s: 60.0,
    })
    .await
    .map_err(|why| Error::Failed(why.raised))?;
    if refused.is_empty() {
        return done("보냈다");
    }
    let refused: Vec<&str> = refused.iter().map(|(address, _)| address.as_str()).collect();
    done(format!("보냈다. 받지 않은 주소: {}", refused.join(", ")))
}

/// The bot's token and the chat that is his, as the settings of his coding tools keep them.
fn bot(places: &Places) -> Result<(String, String), Error> {
    let home = places.home.join(".config/codex/telegram");
    let read = |name: &str| fs::read_to_string(home.join(name)).map_err(|why| Error::Failed(files::exception(&why)));
    let written = Re::new(r#"TELEGRAM_BOT_TOKEN=["']?([^"'\s]+)"#, Flags::EMPTY).map_err(|_why| Error::Failed("error"))?;
    let env = read("token.env")?;
    let token = written.search(&env).map_err(|_why| Error::Failed("error"))?.and_then(|found| found.group(1));
    let token = token.ok_or(Error::Failed("TypeError"))?.to_owned();
    let profiles: toml::Table = toml::from_str(&read("profiles.toml")?).map_err(|_why| Error::Failed("TOMLDecodeError"))?;
    let chosen = profiles.get("default_profile").ok_or(Error::Failed("KeyError"))?;
    let chosen = chosen.as_str().ok_or(Error::Failed("KeyError"))?;
    let listed = profiles.get("profiles").ok_or(Error::Failed("KeyError"))?;
    let profile = listed.as_table().ok_or(Error::Failed("TypeError"))?.get(chosen).ok_or(Error::Failed("KeyError"))?;
    let chat = profile.as_table().ok_or(Error::Failed("TypeError"))?.get("chat_id").ok_or(Error::Failed("KeyError"))?;
    let chat = match chat {
        toml::Value::String(said) => said.clone(),
        toml::Value::Integer(number) => number.to_string(),
        toml::Value::Float(number) => value::str(&(*number).into()),
        toml::Value::Boolean(yes) => value::str(&(*yes).into()),
        toml::Value::Datetime(at) => at.to_string(),
        toml::Value::Array(_) | toml::Value::Table(_) => return Err(Error::Failed("TypeError")),
    };
    Ok((token, chat))
}

/// Its address holds the token, so a failure is named by its kind alone.
fn unreached(why: &OutError) -> Error {
    Error::Telegram(match why {
        OutError::HttpStatus { .. } => "HTTPError",
        OutError::Timeout(_) => "TimeoutError",
        OutError::Incomplete(_) => "RemoteDisconnected",
        // the exchange broke off once the line stood
        OutError::Network(words) if words == "HTTP exchange failed" => "ConnectionResetError",
        OutError::Refused(_)
        | OutError::ModelRefused { .. }
        | OutError::Declined(_)
        | OutError::CutShort(_)
        | OutError::HaruError { .. }
        | OutError::Forbidden(_)
        | OutError::TooLarge(_)
        | OutError::Tls(_)
        | OutError::Decode(_)
        | OutError::Network(_) => "URLError",
    })
}

pub(super) async fn telegram(places: &Arc<Places>, act: &Value, folder: &Path) -> Result<Done, Error> {
    let places = Arc::clone(places);
    let (token, chat) = super::aside(move || Ok(bot(&places)?)).await?;
    let files = list_field(act, "files").map_err(Error::from)?;
    let messages = std::iter::once(("sendMessage", None)).chain(files.iter().map(|file| ("sendDocument", Some(file))));
    for (method, file) in messages {
        let edge = uuid4_hex().map_err(|why| Error::Failed(files::exception(&why)))?;
        let mut fields = vec![("chat_id", chat.clone())];
        if file.is_none() {
            fields.push(("text", said(act, "body")?));
        }
        let mut body = Vec::new();
        for (key, said) in fields {
            body.extend_from_slice(format!("--{edge}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{said}\r\n").as_bytes());
        }
        if let Some(file) = file {
            let name = text_field(file, "name").map_err(Error::from)?.replace('"', "'");
            let head = format!(
                "--{edge}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            );
            let (frozen, folder) = (file.clone(), folder.to_path_buf());
            let data = super::aside(move || Ok(fs::read(files::frozen(&frozen, &folder)?)?)).await?;
            body.extend_from_slice(head.as_bytes());
            body.extend(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{edge}--\r\n").as_bytes());
        let mut request = HttpReq {
            url: format!("https://api.telegram.org/bot{token}/{method}").into(),
            method: Method::Post,
            body: Some(body),
            timeout_s: 120.0,
            read_mode: ReadMode::Head,
            decode: Decode::Raw,
            redact_url: true,
            error_body: false,
            ..HttpReq::default()
        };
        request.headers.set("Content-Type", format!("multipart/form-data; boundary={edge}"));
        net::http(request).await.map_err(|why| {
            // the body of a redirect is read before it is followed: cut there, urllib raises what is no OSError
            if why.body_cut() { Error::Failed("IncompleteRead") } else { unreached(&why) }
        })?;
    }
    done("보냈다")
}
