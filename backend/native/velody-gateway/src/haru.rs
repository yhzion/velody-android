//! G2, the modes of a phone and, when it is ported, the Haru conversation (`voice_gateway.py`): `lyrics_now`, `as_wav`,
//! `goes_silent`, `may_speak`, `set_state`, `set_mode`, `mute`, `fall_silent`, `transcript_text`, `boss_context`,
//! `open_haru`, `resume_session`, `close_haru`, `hold_haru`, `rest`, `release_haru`, `addressed`, `distill`. The
//! state queries of the Python are in `phone`. Needs `speak` (G3), `hearing` (G4), `support` (G18) and `speech` (G22),
//! which call into it.

use velody_serve::{Stop, not_yet};

use crate::passed::Opening;
use crate::phone::{Mode, PhoneRef, State as PhoneState};

/// Of `Phone`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// An action asked to hold the conversation (#87).
    pub holding: bool,
    /// Whether the conversation was open when she fell silent for conversation support.
    pub open_before: bool,
}

/// Conversation support begins: she breaks off, and the microphone opens for her to listen.
///
/// # Errors
/// What breaking off raises.
pub async fn goes_silent(_phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G2", "goes_silent")
}

/// Conversation support is over: the microphone goes back to what it was.
///
/// # Errors
/// What changing the mode raises.
pub async fn may_speak(_phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G2", "may_speak")
}

/// The words of the song that plays on the phone, "" when none plays or nobody knows them.
#[must_use]
pub fn lyrics_now(_phone: &PhoneRef) -> String {
    not_yet("G2", "lyrics_now")
}

/// # Errors
/// What telling the phone raises.
pub async fn set_state(_phone: &PhoneRef, _state: PhoneState) -> Result<(), Stop> {
    not_yet("G2", "set_state")
}

/// `report`: what Haru is to say first.
///
/// # Errors
/// What changing the mode raises.
pub async fn set_mode(_phone: &PhoneRef, _mode: Mode, _reason: &str, _report: Option<String>) -> Result<(), Stop> {
    not_yet("G2", "set_mode")
}

/// She stops at once, and what waits of her voice is dropped.
pub fn fall_silent(_phone: &PhoneRef) {
    not_yet("G2", "fall_silent")
}

/// Haru is told something while it talks.
pub fn steer(_phone: &PhoneRef, _text: &str) {
    not_yet("G2", "steer")
}

/// # Errors
/// What opening the conversation raises.
pub async fn open_haru(_phone: &PhoneRef, _opening: Opening) -> Result<(), Stop> {
    not_yet("G2", "open_haru")
}

/// # Errors
/// What closing it raises.
pub async fn close_haru(_phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G2", "close_haru")
}

/// Stops the conversation while an action checks facts.
///
/// # Errors
/// What muting raises.
pub async fn hold_haru(_phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G2", "hold_haru")
}

/// What she is doing while neither she nor Haru speaks.
///
/// # Errors
/// What telling the phone raises.
pub async fn rest(_phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G2", "rest")
}

/// The conversation goes on once nothing is being worked on any more.
///
/// # Errors
/// What opening it raises.
pub async fn release_haru(_phone: &PhoneRef, _action_done: bool) -> Result<(), Stop> {
    not_yet("G2", "release_haru")
}

/// Whether he is talking to Velody: pushed to talk, or called her by name lately.
#[must_use]
pub fn addressed(_phone: &PhoneRef) -> bool {
    not_yet("G2", "addressed")
}

/// The day's talk is turned into what she remembers.
///
/// # Errors
/// What that raises.
pub async fn distill(_phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G2", "distill")
}

/// What she is saying may be no answer to him after all: the rest of it waits until that is known.
pub fn withhold_haru(phone: &PhoneRef) {
    // without Haru nothing of hers waits: she is only not invited any more
    phone.borrow_mut().invited_at = f64::NEG_INFINITY;
}

/// What Haru has said goes into the transcript.
pub fn flush_assistant_turn(_phone: &PhoneRef) {
    not_yet("G2", "flush_assistant_turn")
}

/// He has spoken into an answer that is late already: the rest of it is stale.
pub fn end_late_answer(_phone: &PhoneRef) {
    not_yet("G2", "end_late_answer")
}
