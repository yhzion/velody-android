//! What a job that reads his mail or calendar may ask for, from `backend/private_read.py`: the search and the days it stands for.

use crate::agent_reach::refused;
use crate::company_read::seoul;
use crate::py::{
    date::{Date, DateTime},
    num,
    raised::{Raised, Result, re},
    text, value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The tools, and the consent each account needs for them: his own, then the company's.
pub const TOOLS: [(&str, [&str; 2]); 3] =
    [("mail_search", ["mail", "company_mail"]), ("mail_read", ["mail", "company_mail"]), ("calendar_events", ["calendar", "company"])];

/// The most days of a calendar at once.
const DAYS: i64 = 62;
const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// Where mail is looked for.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Where {
    Inbox,
    Sent,
    All,
}

/// What a search for mail is made of, for both accounts: words that must all stand there, days, and what is left out.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Search {
    pub words: Vec<String>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub since: Option<DateTime>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub until: Option<DateTime>,
    #[serde(rename = "where")]
    pub place: Where,
    pub unread: bool,
    pub attachments: bool,
    pub max: i64,
}

/// `int(given[key])` between 1 and `most`; none when nothing is said.
pub fn number(given: &Map<String, Value>, key: &str, most: i64) -> Result<Option<i64>> {
    let Some(said) = given.get(key).filter(|said| value::truthy(said)) else { return Ok(None) };
    let wrong = || refused(format!("{key}는 수다"));
    let found = match said {
        Value::String(written) => num::int_of(written).map_err(|_unreadable| wrong())?,
        Value::Bool(_) | Value::Number(_) => match value::int(said) {
            Some(whole) => whole,
            None => num::trunc(value::number(said).ok_or_else(wrong)?).map_err(|unfit| match unfit {
                num::NumError::Overflow => Raised::Python("OverflowError"),
                num::NumError::Value => wrong(),
            })?,
        },
        _ => return Err(wrong()),
    };
    Ok(Some(i64::try_from(found.max(1).min(i128::from(most))).unwrap_or(most)))
}

pub fn day(said: &str, key: &str, today: Date) -> Result<Date> {
    let said = text::lower(text::strip(said));
    if let Some(by) = [("yesterday", -1), ("today", 0), ("tomorrow", 1)].iter().find(|(word, _)| *word == said) {
        return Ok(today.add_days(by.1)?);
    }
    if re!(r"(?:mon|tues?|wed(?:nes)?|thu(?:rs?)?|fri|sat(?:ur)?|sun)(?:day)?").fullmatch(&said)?.is_some() {
        let day = WEEKDAYS.iter().zip(0_i64..).find(|(name, _)| said.starts_with(**name)).map_or(0, |(_, n)| n);
        return Ok(today.add_days(day.saturating_sub(today.weekday()).rem_euclid(7))?);
    }
    let at = DateTime::fromisoformat(&said)
        .map_err(|_unreadable| refused(format!("{key}는 2026-12-24 같은 날짜나 today, tomorrow, 요일의 영어 이름이다")))?;
    Ok(if at.offset().is_some() { at.astimezone(&seoul()?)?.date() } else { at.date() })
}

pub fn midnight(said: &str, key: &str, today: Date) -> Result<DateTime> {
    Ok(DateTime::midnight(day(said, key, today)?).in_zone(&seoul()?)?)
}

/// `now`: the time of this computer. Words that are syntax of one account's search are refused.
pub fn search(given: &Map<String, Value>, now: DateTime) -> Result<Search> {
    let operator = re!(
        r"(?i)(?<![\w@.])(?:in|is|has|from|to|cc|bcc|subject|label|category|filename|newer(?:_than)?|older(?:_than)?|after|before|received|hasattachments?)\s*[:=<>]"
    );
    let terms = |key: &str| -> Result<Vec<String>> {
        let said = value::said(given, key);
        if operator.search(&said)?.is_some() {
            return Err(refused(format!(
                "{key}에는 찾을 말만 쓴다. in:, is:, from:, newer_than: 같은 검색 문법은 쓸 수 없고, from, to, subject, days, after, before, unread, attachments, where로 나누어 적는다"
            )));
        }
        let said = text::slice_chars(&said, None, Some(200));
        Ok(re!(r"[\w@.+&'-]+")
            .finditer(&said)?
            .iter()
            .filter_map(|term| term.group(0))
            .map(|term| text::strip_of(term, "-+.'&"))
            .filter(|term| !term.is_empty())
            .map(|term| if matches!(term, "AND" | "OR" | "NOT" | "NEAR" | "AROUND") { text::lower(term) } else { term.to_owned() })
            .collect())
    };
    let (words, from, to, subject) = (terms("words")?, terms("from")?, terms("to")?, terms("subject")?);
    let zone = seoul()?;
    let now = now.astimezone(&zone)?;
    let at_midnight =
        |key: &str| given.get(key).filter(|said| value::truthy(said)).map(|said| midnight(&value::str(said), key, now.date())).transpose();
    let (after, until) = (at_midnight("after")?, at_midnight("before")?);
    let mut days = number(given, "days", 3650)?;
    if days.is_none() && after.is_none() && until.is_none() && [&words, &from, &to, &subject].iter().all(|terms| terms.is_empty()) {
        days = Some(1);
    }
    let recent = days.map(|days| now.add_days(days.saturating_neg())?.in_zone(&zone)).transpose()?;
    let since = match (after, recent) {
        (Some(after), Some(recent)) => Some(if recent.timestamp()? > after.timestamp()? { recent } else { after }),
        (after, recent) => after.or(recent),
    };
    let place = match value::said(given, "where").as_str() {
        "" | "inbox" => Where::Inbox,
        "sent" => Where::Sent,
        "all" => Where::All,
        _ => return Err(refused("where는 inbox, sent, all 가운데 하나다")),
    };
    let yes = |key: &str| given.get(key) == Some(&Value::Bool(true));
    let max = number(given, "max", 50)?.unwrap_or(20);
    Ok(Search { words, from, to, subject, since, until, place, unread: yes("unread"), attachments: yes("attachments"), max })
}

/// The days from `from` to `to`, both of them included.
pub fn span(given: &Map<String, Value>, now: DateTime) -> Result<(Date, Date)> {
    let today = now.astimezone(&seoul()?)?.date();
    let said = |key: &str, unsaid: &str| Some(value::said(given, key)).filter(|said| !said.is_empty()).unwrap_or_else(|| unsaid.to_owned());
    let first = day(&said("from", "today"), "from", today)?;
    let last = day(&said("to", "tomorrow"), "to", today)?;
    if first > last || last > first.add_days(DAYS)? {
        return Err(refused(format!("to는 from과 같거나 뒤이고, 한 번에 {DAYS}일까지 볼 수 있다")));
    }
    Ok((first, last))
}
