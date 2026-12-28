//! S13, lessons (`lesson.py`, `lesson_prompts.py`).
#![allow(dead_code, reason = "what the board and the sockets read of a lesson; whoever collects them takes this line away")]

use serde_json::Value;

/// One lesson on one device (`Lecture`).
pub(crate) struct Lecture {
    /// The id of its request.
    pub req: Value,
    /// It has the screen for its board.
    pub begun: bool,
    /// Nothing more of it is said.
    pub over: bool,
}
