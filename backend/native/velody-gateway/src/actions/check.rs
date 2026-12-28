//! G11, what an answer may do: the checks (`actions.py`): `barred`, `own`, `check_dev`, `check_agent`, `may_read`,
//! `check_allow`, `check_job`, `check_memory`, `check_navigate`, `check_clear`, `check_song`, `wish`, `check_music`,
//! `check_decision`, `decide`, `withdraw`, `own_question`, `update_question`, `decline`, `update`, `no_update`.
//! Needs G8 and calls what it allows.

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The last order for his agent, and when (`time.time`).
    pub last_order: Option<(String, f64)>,
}
