//! G24, the development loop: review, merge, release (the rest of `dev_loop.py`). Needs `loop` (G23) and `delivery`
//! (G25).

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::dev::{DevLoop, DevTask};

impl DevLoop {
    /// He has it tried again though nobody knows what came of the last request; `None` when that is over.
    ///
    /// # Errors
    /// What GitHub or git raises.
    pub async fn retry(&self, _task: DevTask) -> Result<Option<DevTask>, Stop> {
        not_yet("G24", "retry")
    }

    /// He gives it up though nobody knows whether it was merged.
    ///
    /// # Errors
    /// What GitHub raises.
    pub async fn cancel(&self, _task: DevTask) -> Result<Option<DevTask>, Stop> {
        not_yet("G24", "cancel")
    }

    /// A pull request that somebody else has merged or closed leaves the list.
    ///
    /// # Errors
    /// When the tasks cannot be written.
    pub async fn reconcile(&self, _prs: Option<&HashMap<i64, Map<String, Value>>>) -> Result<(), Stop> {
        not_yet("G24", "reconcile")
    }

    /// Brings main into its pull request without a model: ("done", head), ("current", "") or ("unfit", why).
    ///
    /// # Errors
    /// What git raises.
    pub async fn refresh(&self, _task: &DevTask) -> Result<(String, String), Stop> {
        not_yet("G24", "refresh")
    }

    /// Sends the implementer back to a pull request that cannot be applied; `None` when that has been tried.
    ///
    /// # Errors
    /// What launching raises.
    pub async fn repair(&self, _task: &DevTask, _why: &str) -> Result<Option<DevTask>, Stop> {
        not_yet("G24", "repair")
    }

    /// Whether its next turn may begin (`_over`).
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn over(&self, _task: &DevTask) -> Result<bool, Stop> {
        not_yet("G24", "_over")
    }

    /// One look at a task that is worked on.
    ///
    /// # Errors
    /// What git, GitHub or Rex raise.
    pub async fn poll(&self, _task: DevTask) -> Result<DevTask, Stop> {
        not_yet("G24", "poll")
    }

    /// The name of the tab that reviews it (`_review_label`).
    #[must_use]
    pub fn review_label(&self, _task: &DevTask) -> String {
        not_yet("G24", "_review_label")
    }

    /// He has agreed to it; `closes`: the twins that his question named.
    ///
    /// # Errors
    /// What git or GitHub raise.
    pub async fn approve(&self, _task: DevTask, _closes: Option<IndexMap<String, Vec<Value>>>) -> Result<DevTask, Stop> {
        not_yet("G24", "approve")
    }

    /// Where its release stands; `check_app`: GitHub is asked about the app.
    ///
    /// # Errors
    /// What GitHub raises.
    pub async fn release_status(&self, _task: DevTask, _check_app: bool) -> Result<DevTask, Stop> {
        not_yet("G24", "release_status")
    }

    /// He sends back what `task` was when he was shown it; `None` when it has changed since.
    ///
    /// # Errors
    /// What GitHub raises.
    pub async fn reject(&self, _task: DevTask, _reason: &str) -> Result<Option<DevTask>, Stop> {
        not_yet("G24", "reject")
    }
}
