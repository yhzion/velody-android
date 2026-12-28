//! G13, booked work and agent jobs as he hears of them (`actions.py`): `_unbook`, `check_later`, `_timed`,
//! `_booking`, `keep_time`, `run_due`, `_tell_booked`, `_remind`, `_run_booked`, `follow`, `file_task`, `_outside`,
//! `_do`, `ordered`, `_job_news`, `agent_asks`, `agent_prompt`. Needs G12, `agent_jobs` (G21) and O6.

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::actions::ActionsRef;
use crate::answer::{Checked, Refused, TurnRef};
use crate::passed::{JobRef, Said};
use crate::phone::PhoneRef;

/// Work booked for later: books, moves, shows or cancels it.
///
/// # Errors
/// Why it is refused.
pub async fn check_later(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    not_yet("G13", "check_later")
}

/// Runs what has become due, for as long as the gateway lives.
///
/// # Errors
/// What ends it.
pub async fn keep_time(_actions: &ActionsRef) -> Result<(), Stop> {
    not_yet("G13", "keep_time")
}

/// Watches a job until it is over, does what it wants done outside, and tells him; `moment`: the screen that shows it.
///
/// # Errors
/// What ends it.
pub async fn follow(_actions: &ActionsRef, _job: JobRef, _moment: &str) -> Result<(), Stop> {
    not_yet("G13", "follow")
}

/// What his agent is given to work from.
pub fn agent_prompt(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _order: &str,
    _turns: &Said,
    _more: &str,
    _found: &str,
    _read: bool,
) -> String {
    not_yet("G13", "agent_prompt")
}
