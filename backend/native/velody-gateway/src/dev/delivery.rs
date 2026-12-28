//! G25, delivery and the roll's receipts (`dev_delivery.py`). Needs O8.

use serde_json::{Map, Value};
use velody_serve::not_yet;

use crate::dev::{DevLoop, DevTask};
use crate::passed::{PublishTurn, Undelivered};

// `dev_delivery.Delivery` and its `Publications` hold nothing but the loop they belong to: they are parts of it.

impl DevLoop {
    /// Publishes the app of a merged change.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub async fn publish(&self, _task: &mut DevTask) -> Result<(), Undelivered> {
        not_yet("G25", "publish")
    }

    /// Whether the app is public.
    ///
    /// # Errors
    /// Why that cannot be said.
    pub async fn app(&self, _task: &mut DevTask) -> Result<(), Undelivered> {
        not_yet("G25", "app")
    }

    /// Rolls the servers to it.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub async fn rollout(&self, _task: &mut DevTask) -> Result<(), Undelivered> {
        not_yet("G25", "rollout")
    }

    /// Takes away what a released task leaves.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub async fn cleanup(&self, _task: &mut DevTask) -> Result<(), Undelivered> {
        not_yet("G25", "cleanup")
    }

    /// The turn of one publisher at a time (`Publications.turn`).
    ///
    /// # Errors
    /// When another has it.
    pub async fn publish_turn(&self) -> Result<PublishTurn, Undelivered> {
        not_yet("G25", "turn")
    }

    /// The versions that are reserved, by tag (`Publications.records`).
    ///
    /// # Errors
    /// When they cannot be read.
    pub async fn publications(&self) -> Result<Map<String, Value>, Undelivered> {
        not_yet("G25", "records")
    }
}
