//! What a job that reads his mail or calendar is answered, and from which of his accounts, from `backend/private_read.py`: his own
//! at Google (`google_read`, and `calendar` for what stands in his calendar there) and that of his company. Each account is asked
//! only when he lets it be read; the job is told which account each thing comes from. What it has read of mail can be moved later
//! (`mail`), and of the calendar changed, only by what was shown to it here. What may be asked for is
//! `velody_logic::private_read`: anything that does not belong to a way to read reaches neither account.

use crate::calendar::{Calendars, Connector, Error};
use crate::google_read;
use crate::mail::Mails;
use crate::microsoft;
use serde::Serialize;
use serde_json::{Map, Value};
use velody_logic::calendars::Calendar;
use velody_logic::company_read::{self, seoul};
use velody_logic::private_read::{self as rules, Search};
use velody_logic::py::{
    date::{Date, DateTime},
    num::json_dumps,
    raised::Raised,
    text, value,
};
use velody_logic::sys;

const GOOGLE: &str = "보스의 구글 계정";
const COMPANY: &str = "회사 마이크로소프트 계정";
/// Of each account.
const CHARS: i64 = 60_000;

fn raised(why: Raised) -> Error {
    match why {
        Raised::Ours("Refused", words) => Error::Refused(words),
        Raised::Python(kind) | Raised::Ours(kind, _) => Error::Failed(kind),
        Raised::Pattern(_) => Error::Failed("error"),
    }
}

/// What is asked of each account.
enum Asked {
    Search(Search),
    Days(Date, Date),
    Mail(String),
}

fn told(found: impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(found).map_err(|_why| Error::Failed("TypeError"))
}

fn now() -> Result<DateTime, Error> {
    let zone = seoul().map_err(raised)?;
    DateTime::from_timestamp_in(sys::wall_secs(), &zone).map_err(|_why| Error::Failed("OSError"))
}

/// The answer for the job's agent; `may`: what he lets it read (`means`). `Error::Refused` when none of the accounts he allows has
/// one.
pub async fn read<C: Connector>(
    tool: &str,
    given: &Map<String, Value>,
    may: &[String],
    calendars: &Calendars<C>,
    mails: &Mails<C>,
) -> Result<String, Error> {
    let (_, consents) = rules::TOOLS.into_iter().find(|(name, _)| *name == tool).ok_or(Error::Failed("KeyError"))?;
    let [mut own, mut his] = consents.map(|consent| may.iter().any(|one| one == consent));
    let asked = match tool {
        "mail_search" => Asked::Search(rules::search(given, now()?).map_err(raised)?),
        "calendar_events" => {
            let (first, last) = rules::span(given, now()?).map_err(raised)?;
            Asked::Days(first, last)
        }
        _ => {
            let id = value::said(given, "id");
            if id.starts_with(microsoft::ID) || id.starts_with(company_read::ID) {
                own = false;
            } else {
                his = false;
            }
            Asked::Mail(id)
        }
    };
    let (mut answers, mut failed) = (Vec::new(), Vec::new());
    for (account, allowed) in [(GOOGLE, own), (COMPANY, his)] {
        if !allowed {
            continue;
        }
        let company = account == COMPANY;
        let found = match &asked {
            Asked::Days(first, last) => {
                let calendar = if company { Calendar::Company } else { Calendar::Google };
                calendars.entries(calendar, *first, *last, &value::said(given, "query")).await.and_then(told)
            }
            Asked::Search(search) if company => calendars.company().mails(search).await.and_then(told),
            Asked::Search(search) => google_read::mails(calendars.company().connector(), search).await,
            Asked::Mail(id) if company => calendars.company().mail(id).await.and_then(told),
            Asked::Mail(id) => google_read::mail(calendars.company().connector(), id).await,
        };
        let found = match found {
            Ok(found) => found,
            Err(why) => {
                let Some(words) = why.unread() else { return Err(why) };
                failed.push((account, format!("{words}.")));
                continue;
            }
        };
        let seen = match &asked {
            Asked::Search(_) => found.get("mails").and_then(Value::as_array).map_or(&[][..], Vec::as_slice),
            Asked::Mail(_) => std::slice::from_ref(&found),
            Asked::Days(..) => &[],
        };
        mails.note(&seen.iter().filter_map(Value::as_object).cloned().collect::<Vec<_>>());
        answers.push((account, json_dumps(&found, false, false, false)));
    }
    let Some((_, first)) = answers.first() else {
        let why = failed.into_iter().map(|(_, words)| words).collect::<Vec<_>>().join(" ");
        return Err(Error::Refused(if why.is_empty() {
            "보스가 이 계정을 읽도록 허용하지 않았다".to_owned()
        } else {
            why
        }));
    };
    if !his {
        return Ok(first.clone());
    }
    let answered = answers.iter().map(|(account, words)| format!("[{account}]\n{}", text::slice_chars(words, None, Some(CHARS))));
    let failed = failed.iter().map(|(account, words)| format!("[{account}] 읽지 못했다: {words}"));
    Ok(answered.chain(failed).collect::<Vec<_>>().join("\n\n"))
}
