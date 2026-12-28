//! G21, agent jobs and their boxes (`agent_jobs.py`). Needs nothing but the frame. `design.md` section 7: the table is
//! borrowed for short stretches and never over a child; a second lock serves the starting.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::{Map, Value};
use velody_serve::{Stop, Turnstile, not_yet};

use crate::gateway::Core;
use crate::passed::{JobHow, JobRef};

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

/// The jobs of before a restart that he has not been told about.
#[must_use]
pub fn load(_core: &Rc<Core>) -> Vec<JobRef> {
    not_yet("G21", "load")
}

/// Whether no more jobs can be taken on.
#[must_use]
pub fn full(_core: &Rc<Core>) -> bool {
    not_yet("G21", "full")
}

/// What he may still ask about, the latest last.
#[must_use]
pub fn recent(_core: &Rc<Core>) -> Vec<JobRef> {
    not_yet("G21", "recent")
}

/// Starts a job; `prompt` is what its box is given.
///
/// # Errors
/// When it cannot be started.
pub async fn start(_core: &Rc<Core>, _order: &str, _prompt: &str, _how: JobHow) -> Result<JobRef, Stop> {
    not_yet("G21", "start")
}

/// What is said of the documents of a job that could not place them.
#[must_use]
pub fn placement_problem(_job: &JobRef) -> String {
    not_yet("G21", "placement_problem")
}

/// Brings `job` up to date: whether it has ended, and what it wants to have done.
///
/// # Errors
/// When it cannot be looked at.
pub async fn look(_core: &Rc<Core>, _job: &JobRef) -> Result<(), Stop> {
    not_yet("G21", "look")
}

/// What the job says it is doing now.
#[must_use]
pub fn doing(_core: &Rc<Core>, _job: &JobRef) -> String {
    not_yet("G21", "doing")
}

/// The act `number` of a job, and the folder it lies in.
///
/// # Errors
/// When it cannot be read.
pub async fn act(_core: &Rc<Core>, _job: &JobRef, _number: i64) -> Result<(Map<String, Value>, PathBuf), Stop> {
    not_yet("G21", "act")
}

/// The kinds of what it wants to have done.
#[must_use]
pub fn wanted(_core: &Rc<Core>, _job: &JobRef) -> Vec<String> {
    not_yet("G21", "wanted")
}

/// What of his it has read, or a job it goes on with (`Job.read`).
#[must_use]
pub fn read(_core: &Rc<Core>, _job: &JobRef) -> Vec<String> {
    not_yet("G21", "Job.read")
}

/// Whether an act may be done now; it is said once, for good.
///
/// # Errors
/// When that cannot be written down.
pub async fn spend(_core: &Rc<Core>, _job: &JobRef, _number: i64) -> Result<bool, Stop> {
    not_yet("G21", "spend")
}

/// An act that waits is not done: what is said of the job counts it.
///
/// # Errors
/// When that cannot be written down.
pub async fn taken_up(_core: &Rc<Core>, _job: &JobRef, _number: i64) -> Result<(), Stop> {
    not_yet("G21", "taken_up")
}

/// Whether this is the first time that `what` is done for this job.
///
/// # Errors
/// When that cannot be written down.
pub async fn once(_core: &Rc<Core>, _job: &JobRef, _what: &str) -> Result<bool, Stop> {
    not_yet("G21", "once")
}

/// What came of an act, for the run that waits for it.
///
/// # Errors
/// When it cannot be written down.
pub async fn settle(_core: &Rc<Core>, _job: &JobRef, _number: i64, _good: bool, _text: &str, _note: &str) -> Result<(), Stop> {
    not_yet("G21", "settle")
}

/// Stops a job; false when it had ended.
///
/// # Errors
/// When it cannot be stopped.
pub async fn stop(_core: &Rc<Core>, _job: &JobRef) -> Result<bool, Stop> {
    not_yet("G21", "stop")
}

/// He has heard about it.
///
/// # Errors
/// When that cannot be written down.
pub async fn told(_core: &Rc<Core>, _job: &JobRef) -> Result<(), Stop> {
    not_yet("G21", "told")
}

/// A short piece of work an answer waits for: whether it was done, and what it answered.
///
/// # Errors
/// When it cannot be started.
pub async fn ask(_core: &Rc<Core>, _prompt: &str, _limit: f64) -> Result<(bool, String), Stop> {
    not_yet("G21", "ask")
}
