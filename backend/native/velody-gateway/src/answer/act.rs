//! G7, doing and saying one answer (`answer.py`): the rest of `Answer`. Needs `mind` (G6) and `speak` (G3); calls
//! into the actions (G8 to G12), which call into it.

use serde_json::Value;
use velody_serve::{Stop, not_yet};

use crate::answer::{AnswerRef, Question, TurnRef, Unanswered};

/// One thing the mind wrote (`_take`); false when nothing more is needed from this call.
///
/// # Errors
/// What doing it raises.
pub async fn take(_answer: &AnswerRef, _key: &str, _value: Value, _complete: bool) -> Result<bool, Stop> {
    not_yet("G7", "_take")
}

/// The template is known: is this for her at all, and does the conversation wait for it? (`_begin`)
///
/// # Errors
/// What getting ready raises.
pub async fn begin(_answer: &AnswerRef, _step: &TurnRef) -> Result<(), Stop> {
    not_yet("G7", "_begin")
}

/// Nothing is done for this request, for `why` (`_refuse`).
pub fn refuse(_answer: &AnswerRef, _step: &TurnRef, _why: &str) {
    not_yet("G7", "_refuse")
}

/// Its action is checked and run, and its words are said (`_act`).
///
/// # Errors
/// What doing it raises.
pub async fn act(_answer: &AnswerRef, _step: &TurnRef) -> Result<(), Stop> {
    not_yet("G7", "_act")
}

/// The buttons for a decision that she has asked for without any (`_asked_aloud`).
///
/// # Errors
/// What looking at what waits raises.
pub async fn asked_aloud(_answer: &AnswerRef, _step: &TurnRef, _sentence: &str, _say: &str) -> Result<Option<Question>, Stop> {
    not_yet("G7", "_asked_aloud")
}

/// The facts these requests ask for, side by side (`_look_up`).
///
/// # Errors
/// When he goes on with his sentence.
pub async fn look_up(_answer: &AnswerRef, _waiting: &[TurnRef]) -> Result<(), Stop> {
    not_yet("G7", "_look_up")
}

/// Everything is written: what he has to settle comes last (`_finish`).
///
/// # Errors
/// When the mind wrote no answer.
pub async fn finish(_answer: &AnswerRef) -> Result<(), Unanswered> {
    not_yet("G7", "_finish")
}

/// The requests whose answer the mind has not written, though it has all it needs (`_left_open`).
#[must_use]
pub fn left_open(_answer: &AnswerRef) -> Vec<TurnRef> {
    not_yet("G7", "_left_open")
}

/// Whether the only request read is none for her (`_ends`).
#[must_use]
pub fn ends(_answer: &AnswerRef) -> bool {
    not_yet("G7", "_ends")
}

/// Whether this call takes its time (`_thinks`).
#[must_use]
pub fn thinks(_answer: &AnswerRef) -> bool {
    not_yet("G7", "_thinks")
}

/// Puts `text` to the mind for its next call (`_say_to_mind`).
pub fn say_to_mind(_answer: &AnswerRef, _text: &str) {
    not_yet("G7", "_say_to_mind")
}
