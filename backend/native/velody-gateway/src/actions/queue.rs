//! G14, the queue's news (`actions.py`): `_queue_episode`, `follow_queue`, `_queue_work`, `_queue_hush`,
//! `_save_queue_episode`, `_queue_end`, `_queue_drop`, `_queue_news`, `_queue`, `_queue_press`,
//! `_clear_queue_question`. Needs G12 and `job_queue` (G20).

use std::collections::{HashMap, HashSet};

use velody_serve::Turnstile;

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
