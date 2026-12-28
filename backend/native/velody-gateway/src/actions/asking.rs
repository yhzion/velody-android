//! G12, one thing at a time with him (`actions.py`): `put`, `in_line`, `_work_line`, `_keep`, `_let_go`, `back`,
//! `offer_for`, `undecided`, `_ask`, `_take_the_floor`, `reader`, `_read_out`, `_settled`, `by_button`, `go_on`,
//! `carry_out`, `offer`, `entrust`. Needs G8 and `speak` (G3).

use std::collections::{HashMap, VecDeque};

use velody_serve::{Cancel, Stop, Task, not_yet};

use crate::actions::{ActionsRef, InLine};
use crate::answer::{Deed, Question, QuestionRef, Refused, TurnRef};
use crate::device::Offer;
use crate::passed::{Errand, JobRef, Quiet};
use crate::phone::PhoneRef;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// What is to be settled with him, one after the other, by device.
    pub line: HashMap<String, VecDeque<InLine>>,
    /// The task that works through the line of a device.
    pub asker: HashMap<String, Task>,
    /// The session whose turn is kept from a reply until what follows it has been said, by device.
    pub kept: HashMap<String, PhoneRef>,
}

/// Shows the questions one after the other, beside the conversation.
///
/// # Errors
/// What asking raises.
pub async fn put(_actions: &ActionsRef, _phone: &PhoneRef, _questions: Vec<(TurnRef, Question)>) -> Result<(), Stop> {
    not_yet("G12", "put")
}

/// One thing at a time is settled with him. Returns when the first of `jobs` is on the screen, or at once when
/// something else still waits. `first`: they go before the others.
///
/// # Errors
/// What the first of them raises.
pub async fn in_line(_actions: &ActionsRef, _phone: &PhoneRef, _jobs: Vec<InLine>, _first: bool) -> Result<(), Stop> {
    not_yet("G12", "in_line")
}

/// Puts one question and carries its answer out (`_ask`); sets `shown` once it is on the screen. `true`: he has
/// stopped or left.
///
/// # Errors
/// What asking or carrying out raises.
pub async fn ask(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _shown: &Cancel,
    _turn: Option<TurnRef>,
    _question: QuestionRef,
    _quiet: Option<Quiet>,
) -> Result<bool, Stop> {
    not_yet("G12", "_ask")
}

/// What he agreed to, once: the offer of an action that was made at `offered_at`, and no other. False when it was not done.
///
/// # Errors
/// What doing it raises.
pub async fn carry_out(_actions: &ActionsRef, _phone: &PhoneRef, _offered_at: f64, _run: Deed) -> Result<bool, Refused> {
    not_yet("G12", "carry_out")
}

/// Keeps `offer` as what he may agree to of its kind ("action", "update" or "dev"), from now on.
pub fn offer(_actions: &ActionsRef, _phone: &PhoneRef, _kind: &str, _offer: Offer) {
    not_yet("G12", "offer")
}

/// The one door to a job of the agent: the job, begun or waiting for its turn. `given`: the request whose jobs it is
/// one of; the job is noted there before it can be taken back.
///
/// # Errors
/// When there is no job.
pub async fn entrust(_actions: &ActionsRef, _phone: &PhoneRef, _errand: Errand, _given: Option<&TurnRef>) -> Result<JobRef, Stop> {
    not_yet("G12", "entrust")
}
