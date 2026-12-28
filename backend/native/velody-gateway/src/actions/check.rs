//! G11, what an answer may do: the checks (`actions.py`): `barred`, `own`, `check_dev`, `check_agent`, `may_read`,
//! `check_allow`, `check_job`, `check_memory`, `check_navigate`, `check_clear`, `check_song`, `wish`, `check_music`,
//! `check_decision`, `decide`, `withdraw`, `own_question`, `update_question`, `decline`, `update`, `no_update`.
//! Needs G8 and calls what it allows.

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::actions::ActionsRef;
use crate::answer::{Checked, Deed, Question, QuestionRef, Refused, TurnRef};
use crate::phone::PhoneRef;

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The last order for his agent, and when (`time.time`).
    pub last_order: Option<(String, f64)>,
}

/// Work on the app, as he asked for it.
///
/// # Errors
/// Why it is refused.
pub async fn check_dev(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G11", "check_dev")
}

/// Work for the boss's agent.
///
/// # Errors
/// Why it is refused.
pub async fn check_agent(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G11", "check_agent")
}

/// Lets her read his mail or calendar, or no longer.
///
/// # Errors
/// Why it is refused.
pub async fn check_allow(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G11", "check_allow")
}

/// Stops or cancels what was handed over.
///
/// # Errors
/// Why it is refused.
pub async fn check_job(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G11", "check_job")
}

/// What she is to remember or put right.
///
/// # Errors
/// Why it is refused.
pub async fn check_memory(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _raw: &Map<String, Value>,
) -> Result<Checked, Refused> {
    not_yet("G11", "check_memory")
}

/// Guides him somewhere, or ends that.
///
/// # Errors
/// Why it is refused.
pub async fn check_navigate(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _raw: &Map<String, Value>,
) -> Result<Checked, Refused> {
    not_yet("G11", "check_navigate")
}

/// Takes what is on the screen away.
///
/// # Errors
/// Why it is refused.
pub async fn check_clear(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G11", "check_clear")
}

/// A song of her own.
///
/// # Errors
/// Why it is refused.
pub async fn check_song(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G11", "check_song")
}

/// What he wants done with music.
///
/// # Errors
/// Why it is refused.
pub async fn check_music(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G11", "check_music")
}

/// His yes or no to something that waits.
///
/// # Errors
/// Why it is refused.
pub async fn check_decision(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _raw: &Map<String, Value>,
) -> Result<Checked, Refused> {
    not_yet("G11", "check_decision")
}

/// Asks him once whether what `needs` names (`means.py`) may be read; `then`: what he wanted it for.
///
/// # Errors
/// When he has been asked before.
pub fn may_read(_actions: &ActionsRef, _needs: &str, _then: Option<Deed>) -> Result<Question, Refused> {
    not_yet("G11", "may_read")
}

/// The code's own question in place of `question`, when the mind asks him for a decision that only buttons make.
///
/// # Errors
/// What looking at what waits raises.
pub async fn own_question(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _question: &Question,
    _about: &str,
) -> Result<Option<QuestionRef>, Stop> {
    not_yet("G11", "own_question")
}

/// The question whether to fetch the new `version` now.
pub fn update_question(_actions: &ActionsRef, _phone: &PhoneRef, _version: &str, _heard: &str) -> QuestionRef {
    not_yet("G11", "update_question")
}
