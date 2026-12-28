//! G21, agent jobs and their boxes (`agent_jobs.py`). Needs nothing but the frame. `design.md` section 7: the table is
//! borrowed for short stretches and never over a child; a second lock serves the starting.

use std::cell::RefCell;
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::{Map, Value};
use velody_serve::Turnstile;

/// One job of his agent.
#[derive(Debug)]
pub struct Job {
    pub id: String,
    pub order: String,
    pub device: String,
    /// He has ordered something for a tab,
    pub tabs: bool,
    /// and has pressed the button for this very order.
    pub agreed: bool,
    pub at: f64,
    /// `working`, `done`, `failed`, `stopped`.
    pub state: String,
    pub ended: f64,
    pub told: bool,
    /// Part of an answer, and no job of its own.
    pub chore: bool,
    /// It reads his mail or calendar.
    pub private: bool,
    /// It runs; before that it waits until nothing runs that it must not run beside.
    pub launched: bool,
    pub result: String,
    /// The folder of its files and its conversation, which a later job may go on with.
    pub work: String,
    /// The number of an act -> what came of it: kept with the job, for the folder of a private one goes when it ends.
    pub came: Map<String, Value>,
    /// Where the documents it has placed for him are; none of those of a job that reads his mail or calendar.
    pub files: Vec<Value>,
    pub places: IndexMap<String, String>,
    /// The numbers of what waits to be done.
    pub acts: Vec<Value>,
    /// The question that waits for his button.
    pub waits: String,
    pub looked: f64,
    /// It is known that nothing of it runs any more.
    pub gone: bool,
}

/// The jobs, in the order they were made.
#[derive(Debug, Default)]
pub struct Jobs {
    pub jobs: IndexMap<String, Rc<RefCell<Job>>>,
    /// Boxes that run and that nobody knows any more; `None`: it has not been possible to look for them.
    pub strays: Option<IndexMap<String, Rc<RefCell<Job>>>>,
    /// Held while a job is started.
    pub starting: Turnstile,
}
