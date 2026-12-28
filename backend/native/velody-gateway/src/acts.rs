//! What the gateway needs of `agent_acts.py` that is not written yet (O6, `velody-out::acts`): doing a frozen act, and
//! the tabs there are now (`agent_reach.tabs`); and of his company calendar (O5) that what has been changed is read
//! anew. What he is asked about an act is a rule (`velody_logic::agent_acts`). O6 and O5 fill these in.

use std::path::Path;
use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::actions::ActionsRef;
use crate::gateway::Core;

/// What is said of an act that was done.
pub struct Done {
    pub text: String,
    /// `agent_acts.Short.note`: "partly", "not done" or "unsure" where less was done than was asked; "" for all of it.
    pub note: String,
}

/// Why a frozen act was not done, or why nobody knows whether it was.
pub enum NotDone {
    /// `Changed` and `Refused`: nothing was done.
    No(String),
    /// `Unsure`: it was sent off and no answer says whether it was done.
    Unsure(String),
    /// Anything else it fails with, by the name of its kind: it may hold what is private.
    Failed(String),
    Stop(Stop),
}

/// `agent_acts.do`: does a frozen act whose files lie in `folder`; `before` keeps what it replaces. A cancel does not
/// stop what has begun.
///
/// # Errors
/// Why it was not done.
pub async fn do_act(_core: &Rc<Core>, _act: &Map<String, Value>, _folder: &Path, _before: &Path) -> Result<Done, NotDone> {
    not_yet("O6", "agent_acts.do")
}

/// A terminal there is now.
pub struct Tab {
    pub block: String,
    pub session: String,
    pub tab: String,
    pub title: String,
}

/// `agent_reach.tabs`.
///
/// # Errors
/// When Rex does not say.
pub async fn tabs(_core: &Rc<Core>) -> Result<Vec<Tab>, Stop> {
    not_yet("O6", "agent_reach.tabs")
}

/// `Diary.forget`: what she tells him of his day next is what stands there now.
pub fn forget_diary(_actions: &ActionsRef) {
    not_yet("O5", "Diary.forget")
}
