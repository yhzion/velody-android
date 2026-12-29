//! His company's and his Google mail and calendars through the connectors of his Claude account, from `backend/company_read.py`: what a run
//! may use, how what comes is read, and the words of what cannot be read.

use crate::private_read::Search;
use crate::py::{
    date::DateTime,
    raised::{Raised, Result, re},
    text, value,
};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The clock of the company, and of him.
pub fn seoul() -> Result<TimeZone> {
    TimeZone::get("Asia/Seoul").map_err(|_missing| Raised::Python("OSError"))
}

/// Before the id of a mail: which account it leads back to.
pub const ID: &str = "company:";
pub const BODY_CHARS: usize = 20_000;
/// So many pages of a list are asked of a connector.
pub const PAGES: usize = 8;

/// The connectors of his account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Microsoft,
    Calendar,
    Gmail,
}

impl Of {
    pub fn from_server(name: &str) -> Option<Self> {
        Some(match name {
            "claude.ai Microsoft 365" => Self::Microsoft,
            "claude.ai Google Calendar" => Self::Calendar,
            "claude.ai Gmail" => Self::Gmail,
            _ => return None,
        })
    }

    /// By which its tools are named.
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Microsoft => OF_SERVER,
            Self::Calendar => OF_GOOGLE,
            Self::Gmail => OF_GMAIL,
        }
    }

    pub fn of_tool(tool: &str) -> Option<Self> {
        [Self::Microsoft, Self::Calendar, Self::Gmail].into_iter().find(|of| tool.starts_with(of.prefix()))
    }

    /// As the connector is called where Claude Code names it.
    pub fn server(self) -> &'static str {
        match self {
            Self::Microsoft => "claude.ai Microsoft 365",
            Self::Calendar => "claude.ai Google Calendar",
            Self::Gmail => "claude.ai Gmail",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Microsoft => "Microsoft 365",
            Self::Calendar => "Google Calendar",
            Self::Gmail => "Gmail",
        }
    }

    fn his(self) -> &'static str {
        match self {
            Self::Microsoft => "회사 메일과 일정",
            Self::Calendar => "구글 일정",
            Self::Gmail => "지메일",
        }
    }
}

/// Why it cannot be read now; the empty one of Python is `None`: only this one thing could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    SignedOut,
    Gone,
    Spent,
    Away,
}

impl State {
    /// As the file of the last run keeps it.
    pub fn word(self) -> &'static str {
        match self {
            Self::SignedOut => "signed_out",
            Self::Gone => "gone",
            Self::Spent => "spent",
            Self::Away => "away",
        }
    }

    pub fn read(word: &str) -> Option<Self> {
        Some(match word {
            "signed_out" => Self::SignedOut,
            "gone" => Self::Gone,
            "spent" => Self::Spent,
            "away" => Self::Away,
            _ => return None,
        })
    }
}

/// `company_read.there`: whether the file of the last run (`kept`, read as JSON) shows such a connector, also one that
/// cannot be used just now.
pub fn there(kept: &Value) -> bool {
    let word = kept.get("state").and_then(Value::as_str);
    word == Some("on") || word.and_then(State::read).is_some_and(|state| state != State::Gone)
}

/// Why `state` cannot be read, in plain words, and of which connector.
pub fn why(of: Of, state: Option<State>) -> String {
    let (his, name) = (of.his(), of.name());
    match state {
        Some(State::SignedOut) => {
            format!("이 컴퓨터의 Claude 로그인이 풀려서 {his}을 읽을 수 없다. 컴퓨터에서 Claude에 다시 로그인해야 한다")
        }
        Some(State::Gone) => {
            format!("Claude에 연결해 둔 {name}가 끊겨서 {his}을 읽을 수 없다. claude.ai의 커넥터 설정에서 다시 연결해야 한다")
        }
        Some(State::Spent) => format!("Claude 사용량을 다 써서 지금은 {his}을 읽을 수 없다"),
        Some(State::Away) => format!("{his}에 지금은 닿지 못했다"),
        None => String::new(),
    }
}

/// 10월 3일 오후 2시 5분
pub fn moment(at: f64) -> Result<String> {
    let when = DateTime::from_timestamp_in(at, &seoul()?)?;
    let half = if when.hour() < 12 { "오전" } else { "오후" };
    let hour = Some(when.hour() % 12).filter(|hour| *hour != 0).unwrap_or(12);
    let minute = if when.minute() == 0 { String::new() } else { format!(" {}분", when.minute()) };
    Ok(format!("{}월 {}일 {half} {hour}시{minute}", when.date().month(), when.date().day()))
}

/// The words of `Unread`: for him and the mind, holding nothing of what has come.
pub fn unread(state: Option<State>, until: f64, of: Option<Of>, said: &str, now: f64) -> Result<String> {
    let mut words = match of {
        _ if !said.is_empty() => said.to_owned(),
        Some(of) => why(of, state),
        None => return Err(Raised::Python("KeyError")),
    };
    if words.is_empty() {
        words = format!("{} 계정에서 이것을 읽지 못했다", if of == Some(Of::Microsoft) { "회사" } else { "구글" });
    }
    if state == Some(State::Spent) && until > now {
        words = format!("{words}. {}에 다시 쓸 수 있다", moment(until)?);
    }
    Ok(words)
}

/// An `Unread` with its own words.
pub fn refusal(words: &str) -> Raised {
    Raised::Ours("Unread", words.to_owned())
}

pub const OF_SERVER: &str = "mcp__claude_ai_Microsoft_365__";
pub const OF_GOOGLE: &str = "mcp__claude_ai_Google_Calendar__";
pub const OF_GMAIL: &str = "mcp__claude_ai_Gmail__";

/// What a run may be for, by the connector: the tools that read, and those that change something outside. Anything else of
/// these connectors is never asked for.
const KNOWN: [(&str, &str, &str); 3] = [
    (
        OF_SERVER,
        "outlook_calendar_search outlook_email_search read_resource",
        "outlook_create_event outlook_update_event outlook_delete_event outlook_send_mail outlook_batch_delete_messages outlook_batch_modify_labels",
    ),
    (OF_GOOGLE, "list_events", "create_event update_event delete_event"),
    (OF_GMAIL, "search_threads get_thread", "send_message trash_thread mark_thread_spam unlabel_thread"),
];

/// Whether a run may be for this tool at all; if so, whether it changes something of his.
pub fn changes(tool: &str) -> Option<bool> {
    let (server, name) = tool.rsplit_once("__")?;
    let (_, reads, writes) = KNOWN.iter().find(|(prefix, ..)| prefix.strip_suffix("__") == Some(server))?;
    let among = |names: &str| names.split_ascii_whitespace().any(|one| one == name);
    Some(among(writes)).filter(|writes| *writes || among(reads))
}

/// Every tool of the three connectors by name, so that a run has only the one it is for.
const TOOLS: [(&str, &str); 3] = [
    (
        OF_SERVER,
        "outlook_calendar_search outlook_email_search read_resource outlook_create_event outlook_update_event outlook_delete_event outlook_send_mail
         outlook_batch_delete_messages outlook_batch_modify_labels chat_message_search find_meeting_availability get_granted_scopes get_me
         outlook_create_draft outlook_create_filter outlook_create_label outlook_create_reply_all_draft outlook_create_reply_draft outlook_delete_draft
         outlook_delete_filter outlook_delete_label outlook_find_available_time outlook_forward_mail outlook_modify_labels outlook_modify_thread_labels
         outlook_respond_to_event outlook_send_draft outlook_set_vacation outlook_trash_thread outlook_untrash_thread outlook_update_draft
         outlook_update_label search_people sharepoint_copy_item sharepoint_create_folder sharepoint_delete_item sharepoint_find_site
         sharepoint_folder_search sharepoint_move_item sharepoint_rename_item sharepoint_search sharepoint_update_file sharepoint_upload_file
         teams_create_chat teams_list_channel_messages teams_list_channels teams_list_chats teams_list_teams teams_reply_channel_message
         teams_send_channel_message teams_send_chat_message",
    ),
    (OF_GOOGLE, "list_events search_events get_event create_event update_event delete_event list_calendars respond_to_event suggest_time"),
    (
        OF_GMAIL,
        "apply_sensitive_message_label apply_sensitive_thread_label create_draft create_label delete_draft delete_label download_gmail_attachment
         forward get_draft get_message get_thread label_message label_thread list_drafts list_labels mark_message_spam mark_thread_spam reply
         search_threads send_message trash_message trash_thread unlabel_message unlabel_thread unmark_message_spam unmark_thread_spam untrash_message
         untrash_thread update_draft update_label update_message_labels",
    ),
];

/// Every other connector of his account, denied whole.
const OTHERS: [&str; 11] = [
    "Claude_Docs",
    "Claude_Fleets",
    "Google_Drive",
    "Notion",
    "Canva",
    "Supabase",
    "Context7",
    "Mermaid_Chart",
    "Hugging_Face",
    "PDF_Viewer",
    "Three_js_3D_Viewer",
];

/// `--disallowedTools` of a run: every tool beside its own, by name, and every connector it is not of. `learned`: tools nobody knew
/// that an earlier run has met.
pub fn shut(tool: &str, learned: &BTreeSet<String>) -> String {
    let mine = tool.rsplit_once("__").map_or("", |(server, _)| server);
    let mut denied = learned.clone();
    for (prefix, names) in TOOLS {
        denied.extend(names.split_ascii_whitespace().map(|name| format!("{prefix}{name}")));
        let server = prefix.trim_end_matches("__");
        if server != mine {
            denied.insert(server.to_owned());
        }
    }
    denied.extend(OTHERS.iter().map(|name| format!("mcp__claude_ai_{name}")));
    denied.remove(tool);
    denied.into_iter().collect::<Vec<_>>().join(",")
}

/// Every part of an answer is a piece of JSON; what is none is a remark of the connector, and that nothing came is no part at all.
/// `texts`: the `text` of each part, empty where it has none.
pub fn parts<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<Map<String, Value>> {
    let mut found = Vec::new();
    for said in texts {
        // Claude Code says so for an answer with nothing in it
        if said.ends_with("completed with no output)") {
            continue;
        }
        // a write answers in words, and then what it has done
        let json = match said.find("\n{") {
            Some(at) if !said.starts_with(['{', '[']) => said.get(at..).unwrap_or(said),
            _ => said,
        };
        found.push(match serde_json::from_str(json) {
            Ok(Value::Object(said)) => said,
            _ => Map::from_iter([("remark".to_owned(), json!(text::len_chars(said)))]),
        });
    }
    found
}

/// A time as the connector gives it.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stamp {
    pub date_time: String,
    pub iana_time_zone: Option<String>,
    pub time_zone: Option<String>,
}

/// A time of the connector as it is on this clock.
pub fn here(at: &Stamp) -> Result<DateTime> {
    let written = DateTime::fromisoformat(&at.date_time)?;
    let name = at.iana_time_zone.as_deref().filter(|name| !name.is_empty());
    let name = name.or(at.time_zone.as_deref()).ok_or(Raised::Python("KeyError"))?;
    // jiff does not tell the cases of a name apart, `ZoneInfo` does
    // `ZoneInfo` takes a plain relative path
    if name.contains('\0') || name.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(Raised::Python("ValueError"));
    }
    let zone = TimeZone::get(name).ok().filter(|zone| zone.iana_name() == Some(name));
    let unknown = || text::repr_str(&format!("No time zone found with key {name}"));
    let zone = zone.ok_or_else(|| Raised::Ours("ZoneInfoNotFoundError", unknown()))?;
    let there = written.in_zone(&zone)?.astimezone(&seoul()?)?;
    Ok(DateTime::fromisoformat(&format!("{:.6}", there.civil()))?)
}

pub fn iso(at: DateTime) -> Result<String> {
    let at = if at.offset().is_some() { at } else { at.in_zone(&seoul()?)? };
    let mut written = at.isoformat();
    if at.microsecond() != 0 {
        written.replace_range(19..26, "");
    }
    Ok(written)
}

/// When a mail has come, as his clock has it.
pub fn came(written: &str) -> Result<DateTime> {
    Ok(DateTime::fromisoformat(written)?.astimezone(&seoul()?)?)
}

/// What a connector says of a mail, as far as a search looks at it.
#[derive(Deserialize)]
pub struct Found {
    #[serde(rename = "receivedDateTime")]
    pub received: String,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(rename = "isRead", default)]
    pub is_read: Value,
    #[serde(rename = "hasAttachments", default)]
    pub has_attachments: Value,
}

/// Whether a mail fits what the index could not be asked for.
pub fn fits(mail: &Found, asked: &Search) -> Result<bool> {
    let at = came(&mail.received)?.timestamp()?;
    let subject = text::lower(mail.subject.as_deref().unwrap_or_default());
    let early = asked.since.map(DateTime::timestamp).transpose()?.is_some_and(|since| at < since);
    let late = asked.until.map(DateTime::timestamp).transpose()?.is_some_and(|until| at >= until);
    Ok(!(early
        || late
        || asked.unread && value::truthy(&mail.is_read)
        || asked.attachments && !value::truthy(&mail.has_attachments)
        || asked.subject.iter().any(|word| !subject.contains(&text::lower(word)))))
}

/// Who a mail is from or to. What Exchange names a sent copy by is no address anybody knows.
pub fn who(name: &str, address: &str) -> String {
    let address = if text::upper(address).starts_with("/O=") { "" } else { address };
    if !name.is_empty() && !address.is_empty() && name != address {
        format!("{name} <{address}>")
    } else if address.is_empty() {
        name.to_owned()
    } else {
        address.to_owned()
    }
}

/// The words of a mail that was written as a page.
pub fn plain(page: &str) -> Result<String> {
    let page = re!(r"(?is)<(style|script|head)\b.*?</\1>|<!--.*?-->").sub("", page)?;
    let broken = re!(r"(?i)<br\b[^>]*>|</(?:p|div|tr|li|h\d)>").sub("\n", &page)?;
    let page = text::html_unescape(&re!(r"<[^>]*>").sub("", &broken)?);
    let spaced = re!(r"[^\S\n]+").sub(" ", &page)?;
    Ok(text::strip(&re!(r"\s*\n\s*").sub("\n", &spaced)?).to_owned())
}
