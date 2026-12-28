//! G5, who the boss is talking to while the conversation is open (`side_talk.py`). What is decided is
//! `velody_logic::side_talk`, and `Phone::side` holds it. Here: `_ask`, `sings`, `lets_in`, `reads`, `done_with`,
//! `_once_over`, `ask_ear`, `ask_singing`, and the calling rule of `design.md` section 5: fill the rules' `Phone` from
//! ours, call, read it back, inside one borrow; then perform its `orders`. The requests' course is `handover`
//! (there already). Haru speaks never here: `haru_speaks` is false and `withhold_haru` does nothing until Haru.

use std::rc::Rc;

use velody_logic::side_talk::Sing;
use velody_serve::{Stop, not_yet};

use crate::gateway::Core;
use crate::passed::Shows;
use crate::phone::{Line, PhoneRef, Role};

/// Of `Phone`, what only this slice reads and writes: beside `Phone::side`.
#[derive(Debug, Default)]
pub struct State {}

/// A conversation begins, for `reason`.
pub fn begins(_phone: &PhoneRef, _reason: &str) {
    not_yet("G5", "begins")
}

/// Whether what he began to say at `began` may be for her at all.
#[must_use]
pub fn counts(_phone: &PhoneRef, _began: f64) -> bool {
    not_yet("G5", "counts")
}

/// Whether words of his still keep the turn open beyond `until`.
#[must_use]
pub fn holds(_phone: &PhoneRef, _until: f64) -> bool {
    not_yet("G5", "holds")
}

/// Whether `text` is what she has asked him to sing, or his joy about it.
///
/// # Errors
/// When the wait cannot go on.
pub async fn sings(_phone: &PhoneRef, _text: &str, _began: f64) -> Result<bool, Stop> {
    not_yet("G5", "sings")
}

/// `text` is what has been recognised so far of what he is saying.
pub fn hears(_phone: &PhoneRef, _text: &str, _began: f64) {
    not_yet("G5", "hears")
}

/// Whether the router is to read the words that `handed_over` gave the id `words`.
///
/// # Errors
/// When the wait for the ear cannot go on.
pub async fn lets_in(_phone: &PhoneRef, _words: u64) -> Result<bool, Stop> {
    not_yet("G5", "lets_in")
}

/// What the router makes of `text`, once his sentence is over.
///
/// # Errors
/// When he goes on with it.
pub async fn reads(_phone: &PhoneRef, _text: &str, _kind: &str) -> Result<bool, Stop> {
    not_yet("G5", "reads")
}

/// `text` goes to the router; returns the id of the words. `typed`: they did not come through the microphone.
pub fn handed_over(_phone: &PhoneRef, _text: &str, _line: &Rc<Line>, _shows: Shows, _typed: bool) -> u64 {
    not_yet("G5", "handed_over")
}

/// He goes on with the words of `line`, which are taken back; `answered`: she had begun to answer.
pub fn taken_back(_phone: &PhoneRef, _line: u64, _answered: bool) {
    not_yet("G5", "taken_back")
}

/// The request made of `text` has ended.
pub fn done_with(_phone: &PhoneRef, _text: &str) {
    not_yet("G5", "done_with")
}

/// The router's word on `text`.
#[must_use]
pub fn judged(_phone: &PhoneRef, _text: &str, _kind: &str) -> bool {
    not_yet("G5", "judged")
}

/// Whether `text`, said after `turns`, is meant for her. `music`: a song plays, and may be what was heard.
///
/// # Errors
/// When no model says yes or no.
pub async fn ask_ear(_core: &Rc<Core>, _text: &str, _turns: &[(Role, String)], _music: bool) -> Result<bool, Stop> {
    not_yet("G5", "ask_ear")
}

/// The same of a song that was heard as other words.
///
/// # Errors
/// When no model says yes or no.
pub async fn ask_singing(_core: &Rc<Core>, _text: &str, _moment: &Sing) -> Result<bool, Stop> {
    not_yet("G5", "ask_singing")
}
