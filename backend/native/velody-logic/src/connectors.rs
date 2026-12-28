//! The services she reads for him, from `backend/connectors.py`, as he sees them in the settings of the app: which there are, how
//! each of them stands, what he can do about it. `velody_out::connectors` asks how each stands; here are the words.

use crate::company_read::seoul;
use crate::py::{
    date::DateTime,
    raised::{Raised, Result},
};
use serde_json::{Map, Value};

pub fn title(name: &str) -> Result<&'static str> {
    match name {
        "mail" => Ok("email"),
        "calendar" => Ok("calendar"),
        _ => Err(Raised::Python("KeyError")),
    }
}

/// Oct 3, 2:05 PM; with the year when it is another one than `now`'s.
pub fn moment(at: f64, now: f64) -> Result<String> {
    let zone = seoul()?;
    let when = DateTime::from_timestamp_in(at, &zone)?;
    let this_year = DateTime::from_timestamp_in(now, &zone)?.date().year();
    let year = when.date().year();
    let year = if year == this_year { String::new() } else { format!(" {year},") };
    let hour = Some(when.hour() % 12).filter(|hour| *hour != 0).unwrap_or(12);
    Ok(format!("{} {},{year} {hour}:{}", when.strftime("%b")?, when.date().day(), when.strftime("%M %p")?))
}

/// When something was last read there; `at` 0: never.
pub fn ago(at: f64, now: f64) -> Result<String> {
    if at == 0.0 {
        return Ok("Not read yet".to_owned());
    }
    let minutes = (now - at) / 60.0;
    if minutes.is_nan() {
        return Err(Raised::Python("ValueError"));
    }
    if minutes.is_infinite() {
        return Err(Raised::Python("OverflowError"));
    }
    let minutes = minutes.trunc();
    Ok(if minutes < 1.0 {
        "Just read".to_owned()
    } else if minutes < 60.0 {
        format!("Last read {minutes} min ago")
    } else {
        format!("Last read {}", moment(at, now)?)
    })
}

const READS: &str =
    "Read only. Velody cannot send email or edit events here. The content goes to your selected model provider to prepare replies.";
const CHANGES: &str = "Sending, deleting or moving email and creating, editing or deleting events require separate confirmation each time. Content passes through Claude to your selected model provider to prepare replies.";
const AGAIN: &str = "Check again";
/// What does not work is looked at again when he opens the settings, but not at every touch there.
pub const AGAIN_S: f64 = 5.0;
const APPROVE: &str = "제가 쓰는 비서 앱 '벨로디'가 제 회사 메일과 일정을 읽을 수 있게 승인해 주세요. 읽기 권한이고, 로그인한 사람 본인의 메일과 일정만 볼 수 있어요. 회사 관리자 계정으로 아래 링크를 열고 '수락'을 누르시면 돼요. 누른 뒤에 페이지를 열 수 없다고 나와도 승인은 끝난 거예요.";

/// One thing that can be read by one way, but for how it stands.
pub struct Connector {
    pub id: &'static str,
    pub name: &'static str,
    /// By which way it is read.
    pub by: &'static str,
    /// What he has to know before he signs in or switches it on: that is his consent to it.
    pub about: String,
    /// Whether he signs in to it here.
    pub signs_in: bool,
}

pub fn connectors() -> [Connector; 2] {
    [
        Connector {
            id: "microsoft",
            name: "Work email and calendar",
            by: "Microsoft 365",
            about: format!("{READS} Changes go through Claude only. Sign in with Microsoft. Velody never receives your password."),
            signs_in: true,
        },
        Connector {
            id: "company",
            name: "Work email and calendar",
            by: "Microsoft 365 via Claude",
            about: format!("{CHANGES} Each read or change uses some of your Claude allowance."),
            signs_in: false,
        },
    ]
}

/// How Velody's own sign-in stands (`microsoft.state`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SignedIn {
    Unregistered,
    Off,
    On,
    Expired,
    Admin,
}

fn card<const N: usize>(fields: [(&str, String); N]) -> Map<String, Value> {
    fields.into_iter().map(|(key, value)| (key.to_owned(), Value::String(value))).collect()
}

/// The card of Velody's own sign-in. `missing`: the titles of what was not approved, `shut`: all titles; `waits`: a sign-in of this
/// phone is on its way; `link`: where an administrator approves.
pub fn official(
    state: SignedIn,
    missing: &[&str],
    all: &[&str],
    waits: bool,
    account: String,
    no_app: &str,
    link: impl FnOnce() -> String,
) -> Map<String, Value> {
    use SignedIn::{Admin, Expired, Off, On, Unregistered};
    let shut = if !missing.is_empty() {
        missing
    } else if matches!(state, On | Admin) {
        all
    } else {
        &[]
    };
    let signed = state == On || !missing.is_empty();
    let mut note = match state {
        Unregistered => no_app.to_owned(),
        Expired => "Sign in again to resume reading.".to_owned(),
        Off | On | Admin => String::new(),
    };
    if !missing.is_empty() || state == Admin {
        let then = if signed { "Access resumes automatically after approval." } else { "Select Connect after approval." };
        note = format!("Admin approval pending for {}. One approval is enough. {then}", shut.join(", "));
    } else if waits && state != Unregistered {
        // the page may tell him to wait for the administrator, and never send him back
        note = "Your account will appear after sign-in. If you saw an approval request, you are waiting for admin approval. Then select Connect again."
            .to_owned();
    }
    let status = match state {
        Unregistered => "Not set up",
        Off => "Not connected",
        Admin => "Approval required",
        On if !missing.is_empty() => "Partially active",
        On => "Active",
        Expired => "Signed out",
    };
    let connect = if !missing.is_empty() {
        "Request approval"
    } else {
        match state {
            Off | Admin => "Connect",
            Expired => "Sign in again",
            Unregistered | On => "",
        }
    };
    let asks = !missing.is_empty() || state == Admin || waits && state != Unregistered;
    let share = if asks { format!("{APPROVE}\n\n{}", link()) } else { String::new() };
    card([
        (
            "state",
            match state {
                On => "on",
                Unregistered | Off => "unknown",
                Expired | Admin => "off",
            }
            .to_owned(),
        ),
        ("account", account),
        ("note", note),
        ("status", status.to_owned()),
        ("connect", connect.to_owned()),
        ("disconnect", if signed || state == Expired { "Disconnect" } else { "" }.to_owned()),
        ("again", if missing.is_empty() { "" } else { "Check approval" }.to_owned()),
        ("share", share),
    ])
}

/// How the connector of his Claude account stands (`company_read.state`): its word, when its quota is back and when something
/// was last read.
pub struct Kept {
    pub state: Option<KeptState>,
    pub at: f64,
    pub until: f64,
    pub read: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeptState {
    On,
    Failed(crate::company_read::State),
}

/// The card of the way through Claude.
pub fn through_claude(last: &Kept, now: f64) -> Result<Map<String, Value>> {
    use crate::company_read::State;
    let (status, mut note) = match last.state {
        Some(KeptState::On) => ("Active", String::new()),
        None => ("Not checked", "Connection not verified yet.".to_owned()),
        Some(KeptState::Failed(State::SignedOut)) => {
            ("Signed out", "Sign in again to Claude on your computer to resume reading.".to_owned())
        }
        Some(KeptState::Failed(State::Gone)) => {
            ("Not connected", "Connect Microsoft 365 in the connector settings at claude.ai.".to_owned())
        }
        Some(KeptState::Failed(State::Spent)) => ("Usage limit reached", "Claude usage limit reached.".to_owned()),
        Some(KeptState::Failed(State::Away)) => ("Unreachable", "Cannot reach your work account. Velody will retry shortly.".to_owned()),
    };
    if last.state == Some(KeptState::Failed(State::Spent)) && last.until > now {
        note.push_str(&format!(" Try again at {}.", moment(last.until, now)?));
    }
    let state = match last.state {
        Some(KeptState::On) => "on",
        Some(KeptState::Failed(_)) => "off",
        None => "unknown",
    };
    let again = if note.is_empty() { "" } else { AGAIN };
    Ok(card([
        ("state", state.to_owned()),
        ("status", status.to_owned()),
        ("note", note),
        ("read", ago(last.read, now)?),
        ("again", again.to_owned()),
    ]))
}

/// What the company's card shows while Velody reads all of it itself.
pub fn rests() -> Map<String, Value> {
    card([
        ("state", "unknown".to_owned()),
        ("status", "On standby".to_owned()),
        ("note", "Direct access is active and uses no Claude allowance.".to_owned()),
    ])
}
