//! S6, a performance and what he wishes of it (`performance.py`, `wishes.py`).
#![allow(dead_code, reason = "the frame of a performance; whoever collects its slice takes this line away")]

use crate::state::Session;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use velody_serve::Task;

/// One track, prepared or on a stage (`Performance`). Its fields are this slice's alone: others call its functions.
pub(crate) struct Performance {
    pub rules: velody_logic::performance::Performance,
    /// The screen it is on; `None` while it is only prepared.
    pub session: Option<Rc<RefCell<Session>>>,
    pub model: String,
    pub task: Option<Task>,
}

/// `performance._known`, by track and in the order they came, and `performance.PAST`.
#[derive(Default)]
pub(crate) struct Process {
    pub known: Vec<(String, Rc<RefCell<Performance>>)>,
    pub past: VecDeque<String>,
}
