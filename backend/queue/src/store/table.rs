//! The words of section 3 and the table over them: the states, the events with their
//! arguments (the plan fixes them; anything else is `bad_args`), and the one `cell` match
//! that says for every pair of state and event whether it is refused, with which code, or
//! which rule it calls.

use serde::de::Deserializer;
use serde::de::value::{Error as WordError, StrDeserializer};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value, json};

/// The fifteen states (section 3).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Queued,
    Starting,
    Running,
    AwaitingUser,
    RetryWait,
    Cancelling,
    Uncertain,
    Succeeded,
    Failed,
    Cancelled,
    Declined,
    Unanswered,
    Expired,
    Replaced,
    Unknown,
}

impl State {
    /// The eight terminal states never change (section 3).
    pub fn is_terminal(self) -> bool {
        use State::*;
        matches!(
            self,
            Succeeded | Failed | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown
        )
    }
}

/// The state of an effect (section 7).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectState {
    #[default]
    Proposed,
    Approved,
    Dispatched,
    Applied,
    NotApplied,
    Declined,
    Unanswered,
    Cancelled,
    Unknown,
}

/// What became of an attempt (6.1): `never_ran` never counts toward the three.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    NeverRan,
    Success,
    Proposal,
    Retryable,
    Fatal,
    Lost,
    Unknown,
}

/// His answer to the question of `uncertain` (section 7).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolveAnswer {
    Applied,
    NotApplied,
    Dismiss,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptState {
    Applied,
    NotApplied,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Receiver,
    Local,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub n: i64,
    pub state: ReceiptState,
    pub source: Source,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    pub result: Option<String>,
    pub code: Option<String>,
    pub status: Option<String>,
}

/// One effect of a proposal (section 7). A missing `keyed` must never mean that a repeat
/// is safe; a missing `receiver` reads as no name, which is `bad_proposal`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposed {
    pub n: i64,
    pub payload_hash: String,
    #[serde(default)]
    pub receiver: String,
    pub keyed: bool,
}

/// Any JSON value, held as its canonical text: sorted keys, compact.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct JsonText(pub String);

impl<'de> Deserialize<'de> for JsonText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Value::deserialize(d).map(|v| JsonText(v.to_string()))
    }
}

impl Serialize for JsonText {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

/// What recovery read of an attempt (section 2, 4.5 step 4).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub attempt: i64,
    pub code: Option<String>,
    pub exit: Option<Exit>,
    pub result: Option<JsonText>,
    pub receipt: Option<Receipt>,
    pub effects: Option<Vec<Proposed>>,
    pub effect: Option<i64>,
}

/// Any text is taken: one that names no state contradicts the job's (9.4).
fn told_state<'de, D: Deserializer<'de>>(d: D) -> Result<Option<State>, D::Error> {
    let text = String::deserialize(d)?;
    Ok(State::deserialize(StrDeserializer::<WordError>::new(&text)).ok())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedEpisode {
    pub id: String,
    pub order_no: i64,
}

/// The twenty-eight events, by who raises them (section 3).
#[derive(Debug, Deserialize)]
#[serde(
    tag = "event",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Event {
    Enqueue {},
    Merge {},
    Replace {},
    UserRetry {},
    Cancel {},
    Approve {
        effect: i64,
        payload_hash: String,
        /// The caller verified the payload file against the hash.
        payload: bool,
    },
    Decline {
        effect: i64,
    },
    ResolveApplied {
        effect: i64,
    },
    ResolveNotApplied {
        effect: i64,
    },
    ResolveDismiss {
        effect: i64,
    },
    Told {
        #[serde(deserialize_with = "told_state")]
        state: Option<State>,
        episode: Option<SavedEpisode>,
    },
    Start {
        resource: String,
    },
    RetryDue {},
    LaunchOk {
        attempt: i64,
        claim: Option<String>,
        /// `systemd-run` said yes. Only the launching task knows it; no argument says it.
        #[serde(skip)]
        answered: bool,
    },
    LaunchUnconfirmed {
        #[allow(dead_code, reason = "named by the plan; nothing is written for it")]
        attempt: i64,
    },
    ApprovalDeadline {},
    AgeDeadline {},
    UncertainDeadline {},
    StopOverdue {},
    StopSent {},
    NeverRan(Report),
    ExitOk(Report),
    ExitProposal(Report),
    ExitRetryable(Report),
    ExitFatal(Report),
    AttemptLost(Report),
    EffectUnknown(Report),
    StopConfirmed(Report),
}

impl Event {
    /// The event of a name and its arguments: `bad_event` for a name that is none,
    /// `bad_args` for anything but the object the plan fixes.
    pub fn read(name: &str, args: Value) -> Result<Event, &'static str> {
        // With the name alone, only a name that is none reads as an unknown variant.
        let refused = || match Event::deserialize(json!({"event": name})) {
            Err(e) if e.to_string().starts_with("unknown variant") => "bad_event",
            _ => "bad_args",
        };
        let args = match args {
            Value::Null => Value::Object(Map::new()),
            Value::Object(_) => args,
            Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
                return Err(refused());
            }
        };
        let tagged = [("event".into(), name.into()), ("args".into(), args)];
        serde_json::from_value(Value::Object(tagged.into_iter().collect())).map_err(|error| {
            tracing::debug!("event {name} does not read: {error}");
            refused()
        })
    }

    /// What a recovery event reports, with the outcome it puts on the attempt (4.3).
    pub(super) fn report(self) -> Option<(Outcome, Report)> {
        Some(match self {
            Self::NeverRan(r) => (Outcome::NeverRan, r),
            Self::ExitOk(r) => (Outcome::Success, r),
            Self::ExitProposal(r) => (Outcome::Proposal, r),
            Self::ExitRetryable(r) => (Outcome::Retryable, r),
            Self::ExitFatal(r) => (Outcome::Fatal, r),
            Self::AttemptLost(r) | Self::StopConfirmed(r) => (Outcome::Lost, r),
            Self::EffectUnknown(r) => (Outcome::Unknown, r),
            Self::Enqueue { .. }
            | Self::Merge { .. }
            | Self::Replace { .. }
            | Self::UserRetry { .. }
            | Self::Cancel { .. }
            | Self::Approve { .. }
            | Self::Decline { .. }
            | Self::ResolveApplied { .. }
            | Self::ResolveNotApplied { .. }
            | Self::ResolveDismiss { .. }
            | Self::Told { .. }
            | Self::Start { .. }
            | Self::RetryDue { .. }
            | Self::LaunchOk { .. }
            | Self::LaunchUnconfirmed { .. }
            | Self::ApprovalDeadline { .. }
            | Self::AgeDeadline { .. }
            | Self::UncertainDeadline { .. }
            | Self::StopOverdue { .. }
            | Self::StopSent { .. } => return None,
        })
    }
}

/// What a pair of state and event does: refused with a code, or the rule of the design's
/// table. One arm per group of rows of the design; no arm hides a pair.
pub enum Next {
    Refused(&'static str),
    Already,
    CancelEnding,
    CancelRunning,
    Retry,
    Start,
    LaunchOk,
    LaunchUnconfirmed,
    RetryDue,
    ApprovalDeadline,
    AgeDeadline,
    UncertainDeadline,
    StopOverdue,
    StopSent,
    Approve,
    Decline,
    Resolve(ResolveAnswer),
    Settle,
    Told,
    Evidence,
}

pub fn cell(state: State, event: &Event) -> Next {
    use Event::*;
    use Next as N;
    use State::*;
    match (state, event) {
        // Section 1: enqueue, merge and replace are the admission door; they never reach apply.
        (_, Enqueue {} | Merge {} | Replace {}) => N::Refused("bad_event"),

        // M1: the gateway, for him.
        (Failed | Expired, UserRetry {}) => N::Retry,
        (
            Queued | Starting | Running | AwaitingUser | RetryWait | Cancelling | Uncertain
            | Succeeded | Cancelled | Declined | Unanswered | Replaced | Unknown,
            UserRetry {},
        ) => N::Refused("not_retryable"),
        (Starting | Running, Cancel {}) => N::CancelRunning,
        (Queued | RetryWait | AwaitingUser, Cancel {}) => N::CancelEnding,
        (Cancelling, Cancel {}) => N::Already,
        (Uncertain, Cancel {}) => N::Refused("uncertain"),
        (
            Succeeded | Failed | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            Cancel {},
        ) => N::Refused("terminal"),
        // Section 7 names the order of the checks inside the rules, in every state.
        (_, Approve { .. }) => N::Approve,
        (_, Decline { .. }) => N::Decline,
        (_, ResolveApplied { .. }) => N::Resolve(ResolveAnswer::Applied),
        (_, ResolveNotApplied { .. }) => N::Resolve(ResolveAnswer::NotApplied),
        (_, ResolveDismiss { .. }) => N::Resolve(ResolveAnswer::Dismiss),
        (
            Succeeded | Failed | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            Told { .. },
        ) => N::Told,
        (
            Queued | Starting | Running | AwaitingUser | RetryWait | Cancelling | Uncertain,
            Told { .. },
        ) => N::Refused("not_terminal"),

        // M2: the scheduler.
        (Queued, Start { .. }) => N::Start,
        (
            Starting | Running | AwaitingUser | RetryWait | Cancelling | Uncertain | Succeeded
            | Failed | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            Start { .. },
        ) => N::Refused("not_applicable"),
        (RetryWait, RetryDue {}) => N::RetryDue,
        (
            Queued | Starting | Running | AwaitingUser | Cancelling | Uncertain | Succeeded
            | Failed | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            RetryDue {},
        ) => N::Refused("not_applicable"),
        (_, LaunchOk { .. }) => N::LaunchOk,
        (Starting | Running | Cancelling, LaunchUnconfirmed { .. }) => N::LaunchUnconfirmed,
        (
            Queued | AwaitingUser | RetryWait | Uncertain | Succeeded | Failed | Cancelled
            | Declined | Unanswered | Expired | Replaced | Unknown,
            LaunchUnconfirmed { .. },
        ) => N::Refused("not_applicable"),
        (AwaitingUser, ApprovalDeadline {}) => N::ApprovalDeadline,
        (
            Queued | Starting | Running | RetryWait | Cancelling | Uncertain | Succeeded | Failed
            | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            ApprovalDeadline {},
        ) => N::Refused("not_applicable"),
        (Queued | RetryWait, AgeDeadline {}) => N::AgeDeadline,
        (
            Starting | Running | AwaitingUser | Cancelling | Uncertain | Succeeded | Failed
            | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            AgeDeadline {},
        ) => N::Refused("not_applicable"),
        (Uncertain, UncertainDeadline {}) => N::UncertainDeadline,
        (
            Queued | Starting | Running | AwaitingUser | RetryWait | Cancelling | Succeeded
            | Failed | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            UncertainDeadline {},
        ) => N::Refused("not_applicable"),
        (Cancelling, StopOverdue {}) => N::StopOverdue,
        (
            Queued | Starting | Running | AwaitingUser | RetryWait | Uncertain | Succeeded | Failed
            | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            StopOverdue {},
        ) => N::Refused("not_applicable"),
        (Cancelling, StopSent {}) => N::StopSent,
        (
            Queued | Starting | Running | AwaitingUser | RetryWait | Uncertain | Succeeded | Failed
            | Cancelled | Declined | Unanswered | Expired | Replaced | Unknown,
            StopSent {},
        ) => N::Refused("not_applicable"),

        // M3: recovery from the unit's records. The settle rule keeps the guards of 4.5
        // and falls to evidence (section 2) on a stale or settled attempt.
        (Cancelling, AttemptLost(_)) => N::Refused("not_applicable"),
        (
            Starting | Running | Cancelling,
            NeverRan(_) | ExitOk(_) | ExitProposal(_) | ExitRetryable(_) | ExitFatal(_)
            | AttemptLost(_) | EffectUnknown(_),
        ) => N::Settle,
        (
            Queued | AwaitingUser | RetryWait | Uncertain | Succeeded | Failed | Cancelled
            | Declined | Unanswered | Expired | Replaced | Unknown,
            NeverRan(_) | ExitOk(_) | ExitProposal(_) | ExitRetryable(_) | ExitFatal(_)
            | AttemptLost(_) | EffectUnknown(_),
        ) => N::Evidence,
        (Cancelling, StopConfirmed(_)) => N::Settle,
        (Starting | Running, StopConfirmed(_)) => N::Refused("not_applicable"),
        (
            Queued | AwaitingUser | RetryWait | Uncertain | Succeeded | Failed | Cancelled
            | Declined | Unanswered | Expired | Replaced | Unknown,
            StopConfirmed(_),
        ) => N::Evidence,
    }
}
