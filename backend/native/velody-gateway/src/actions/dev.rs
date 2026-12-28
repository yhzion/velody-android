//! G17, changes of the app as he decides them (`actions.py`: the `_dev` methods and the rest of the class that no
//! other slice names; `coordinator.py`). Needs G12, `dev::loop` (G23) and `dev::merge` (G24).

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use velody_serve::{Stop, Task, Turnstile, not_yet};

use crate::actions::ActionsRef;
use crate::answer::{Question, QuestionRef, TurnRef};
use crate::dev::DevTask;
use crate::device::Track;
use crate::passed::JobRef;
use crate::phone::PhoneRef;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    pub watch: Option<Task>,
    /// Told, or waiting for the phone to be back.
    pub announced: HashSet<(String, String)>,
    /// He hears of these right now.
    pub telling: HashSet<String>,
    /// What he has agreed to, and the changes that are closed with it.
    pub applying: HashMap<String, Vec<String>>,
    /// One new wish at a time is sorted into the list of changes.
    pub order: Turnstile,
    /// The undecided ones that have been compared with each other.
    pub twinned: HashSet<String>,
}

/// Whether she has told him a moment ago what stands in his mail or a calendar, or what a job has found in his files.
#[must_use]
pub fn confides(_actions: &ActionsRef, _phone: &PhoneRef) -> bool {
    not_yet("G17", "confides")
}

/// Whether what a job says may hold something of his.
#[must_use]
pub fn holds_his(_actions: &ActionsRef, _job: &JobRef) -> bool {
    not_yet("G17", "holds_his")
}

/// Whether a job that goes on with `job` must be one that reads his mail or calendar.
#[must_use]
pub fn about_his(_actions: &ActionsRef, _job: &JobRef) -> bool {
    not_yet("G17", "about_his")
}

/// When that time is over, what she has said in it goes.
pub fn forget_private(_actions: &ActionsRef, _phone: &PhoneRef) {
    not_yet("G17", "forget_private")
}

/// From here on `turn` is the request for music that counts.
pub fn supersede(_phone: &PhoneRef, _turn: &TurnRef) {
    not_yet("G17", "supersede")
}

/// He has left: nothing he only wanted to hear or see is worth going on with.
pub fn drop_unfinished(_actions: &ActionsRef, _phone: &PhoneRef) {
    not_yet("G17", "drop_unfinished")
}

/// An answer that is not wanted any more (`Actions.drop`); an order is never taken back this way.
pub fn drop_turn(_turn: &TurnRef) {
    not_yet("G17", "drop")
}

/// The last thing found, for what he asks next.
pub fn keep(_phone: &PhoneRef, _turn: &TurnRef, _found: &str, _private: bool) {
    not_yet("G17", "keep")
}

/// Whether the mind's word on what he wants of the player is to be followed.
#[must_use]
pub fn meant(_phone: &PhoneRef, _turn: &TurnRef, _raw: &Value) -> bool {
    not_yet("G17", "meant")
}

/// The names of his tabs; it asks the observer, so it takes a while.
///
/// # Errors
/// What asking raises.
pub async fn tab_names(_actions: &ActionsRef) -> Result<Vec<String>, Stop> {
    not_yet("G17", "tab_names")
}

/// Which button of `question` his words name.
#[must_use]
pub fn picked(_actions: &ActionsRef, _question: &Question, _words: &str) -> Option<usize> {
    not_yet("G17", "picked")
}

/// Takes the offers that have expired out of the phone's context; what is left in `offers` may be agreed to.
pub fn live_offers(_phone: &PhoneRef) {
    not_yet("G17", "live_offers")
}

/// What he has booked, as the mind numbers it; notes the numbering in `turn`.
#[must_use]
pub fn booked_in_view(_actions: &ActionsRef, _turn: &TurnRef) -> String {
    not_yet("G17", "booked_in_view")
}

/// The song that plays or has just ended, and those that follow it.
#[must_use]
pub fn last_songs(_phone: &PhoneRef) -> Vec<Track> {
    not_yet("G17", "last_songs")
}

/// What "again" plays, or nothing when his words are about another one.
#[must_use]
pub fn once_more(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef) -> Vec<Track> {
    not_yet("G17", "once_more")
}

/// What he is to decide, the oldest first: the ids of the changes.
#[must_use]
pub fn decisions(_actions: &ActionsRef) -> Vec<String> {
    not_yet("G17", "decisions")
}

/// How many changes of the app wait for him and how many are worked on, as pills.
#[must_use]
pub fn change_pills(_actions: &ActionsRef) -> Vec<Value> {
    not_yet("G17", "change_pills")
}

/// The wish goes to the change it belongs to, or he is asked, or a new one is made (`_start_dev`).
///
/// # Errors
/// What the loop raises.
pub async fn start_dev(_actions: &ActionsRef, _phone: &PhoneRef, _order: &str) -> Result<(), Stop> {
    not_yet("G17", "_start_dev")
}

/// Looks anew which changes are not over.
///
/// # Errors
/// What the loop raises.
pub async fn refresh_changes(_actions: &ActionsRef) -> Result<(), Stop> {
    not_yet("G17", "refresh_changes")
}

/// The card of what is worked on (`_show_work`).
pub fn show_work(_actions: &ActionsRef, _device: &str) {
    not_yet("G17", "_show_work")
}

/// The card of all that he has to decide.
pub fn show_decisions(_actions: &ActionsRef, _device: &str) {
    not_yet("G17", "show_decisions")
}

/// A button of the card of what waits: it brings the question with its own buttons.
///
/// # Errors
/// What asking raises.
pub async fn decide_waiting(_actions: &ActionsRef, _phone: &PhoneRef, _do: &str, _value: &str) -> Result<bool, Stop> {
    not_yet("G17", "decide_waiting")
}

/// Looks after the changes, for as long as the gateway lives.
///
/// # Errors
/// What ends it.
pub async fn coordinate(_actions: &ActionsRef) -> Result<(), Stop> {
    not_yet("G17", "coordinate")
}

/// Watches the changes that are worked on, if nobody does.
pub fn watch_dev(_actions: &ActionsRef) {
    not_yet("G17", "watch_dev")
}

/// The question to apply a change or send it back.
#[must_use]
pub fn dev_question(_actions: &ActionsRef, _task: &DevTask) -> QuestionRef {
    not_yet("G17", "dev_question")
}

/// A phone is there: he hears now what came while there was none (`_tell_owed`).
///
/// # Errors
/// What telling raises.
pub async fn tell_owed(_actions: &ActionsRef) -> Result<(), Stop> {
    not_yet("G17", "_tell_owed")
}

/// The cards of the night that he has not put away lie there again (`_lay_kept`).
///
/// # Errors
/// What the loop raises.
pub async fn lay_kept(_actions: &ActionsRef, _device: &str) -> Result<(), Stop> {
    not_yet("G17", "_lay_kept")
}

/// The change with this id, as long as it waits for his decision.
///
/// # Errors
/// What the loop raises.
pub async fn waiting_change(_actions: &ActionsRef, _task_id: &str) -> Result<Option<DevTask>, Stop> {
    not_yet("G17", "waiting_change")
}

/// What he decides about (`coordinator.proposal`): a change that differs in any of it is another one.
#[must_use]
pub fn proposal(_task: &DevTask) -> Vec<Value> {
    not_yet("G17", "proposal")
}
