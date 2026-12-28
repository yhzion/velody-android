//! G6, the mind's calls (`answer.py`): `Turn.draw`, `ObjectReader` (its rules are `velody_logic::answer::reader`),
//! `written`, `said_by`, `tell_about`, `told_about`, `Answer.__init__`, `run`, `_run_calls`, `_play`, `_tell`, `_open`,
//! `_served`, `_checked`, `_read`, `_as_long_as_needed`. `_raon_stream` comes with Raon.
//! Needs O3 and `side_talk` (G5); calls into `act`, `voice` and the actions, which call into it.

use std::rc::Rc;

use futures_util::stream::LocalBoxStream;
use serde_json::Value;
use velody_serve::{Stop, not_yet};

use crate::actions::ActionsRef;
use crate::answer::{Answer, AnswerRef, TurnRef, Unanswered};
use crate::gateway::Core;
use crate::passed::About;
use crate::phone::PhoneRef;

impl Answer {
    /// The answer to one utterance, before anything is asked of the mind.
    #[must_use]
    pub fn new(_actions: &ActionsRef, _phone: &PhoneRef, _turn: TurnRef) -> AnswerRef {
        not_yet("G6", "Answer.__init__")
    }
}

/// Carries the utterance to the end of its answer.
///
/// # Errors
/// When no model gives an answer, or he goes on with his sentence.
pub async fn run(_answer: &AnswerRef) -> Result<(), Unanswered> {
    not_yet("G6", "run")
}

/// A new request of the utterance (`_open`), which is the one being written from here on.
pub fn open(_answer: &AnswerRef, _template: &str) -> TurnRef {
    not_yet("G6", "_open")
}

/// News of something he asked for earlier, worded by the model: whether all of it was said, and the last sentence.
///
/// # Errors
/// What speaking raises.
pub async fn told_about(_actions: &ActionsRef, _phone: &PhoneRef, _about: About) -> Result<(bool, String), Stop> {
    not_yet("G6", "told_about")
}

/// The same, where the last sentence is not asked for.
///
/// # Errors
/// What speaking raises.
pub async fn tell_about(_actions: &ActionsRef, _phone: &PhoneRef, _about: About) -> Result<bool, Stop> {
    not_yet("G6", "tell_about")
}

/// What the model of `role` writes, piece by piece; `thinks`: it may take its time. Dropping the stream ends the call.
pub fn written(
    _core: &Rc<Core>,
    _role: &str,
    _messages: Vec<Value>,
    _max_tokens: u32,
    _thinks: bool,
) -> LocalBoxStream<'static, Result<String, Stop>> {
    not_yet("G6", "written")
}
