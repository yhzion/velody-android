//! G14, the queue's news (`actions.py`): `_queue_episode`, `follow_queue`, `_queue_work`, `_queue_hush`,
//! `_save_queue_episode`, `_queue_end`, `_queue_drop`, `_queue_news`, `_queue`, `_queue_press`,
//! `_clear_queue_question`. Needs G12 and `job_queue` (G20).

use std::collections::{HashMap, HashSet};

use velody_serve::{Stop, Turnstile, not_yet};

use crate::actions::ActionsRef;
use crate::deps::Later;
use crate::passed::News;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// One save of an episode at a time.
    pub episode_save: Turnstile,
    pub episode_syncing: Option<(String, i64)>,
    /// The job whose card each device shows.
    pub cards: HashMap<String, String>,
    /// The devices that have seen the queue once.
    pub seen: HashSet<String>,
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The values of the buttons of the question of the queue that is up.
    pub choices: HashSet<String>,
}

/// Takes the queue's news, for as long as the gateway lives.
///
/// # Errors
/// What ends it.
pub async fn follow_queue(_actions: &ActionsRef) -> Result<(), Stop> {
    not_yet("G14", "follow_queue")
}

/// Does `work` of a callback beside everything else; `failed` when it fails (`_queue_work`).
pub fn queue_work(_actions: &ActionsRef, _work: Later<Result<(), Stop>>, _failed: Option<Box<dyn FnOnce()>>) {
    not_yet("G14", "_queue_work")
}

/// Tells him news of the queue when he can hear it (`_queue_news`).
///
/// # Errors
/// What telling raises.
pub async fn queue_news(_actions: &ActionsRef, _news: News) -> Result<(), Stop> {
    not_yet("G14", "_queue_news")
}

/// Each of these devices' screens is told anew what sub-tasks wait or run on it (`_queue`).
pub fn queue(_actions: &ActionsRef, _devices: &[String]) {
    not_yet("G14", "_queue")
}

/// Takes the question of the queue off the device (`_clear_queue_question`).
pub fn clear_queue_question(_actions: &ActionsRef, _device: &str) {
    not_yet("G14", "_clear_queue_question")
}

/// He has pressed a button about a job of the queue (`_queue_press`).
///
/// # Errors
/// What the queue raises.
pub async fn queue_press(_actions: &ActionsRef, _device: &str, _do: &str, _value: &str) -> Result<(), Stop> {
    not_yet("G14", "_queue_press")
}
