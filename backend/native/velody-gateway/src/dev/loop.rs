//! G23, the development loop: start, tabs, implementer (`dev_loop.py`). Needs O3; `merge` (G24) and `delivery` (G25)
//! with it.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::gateway::Core;

/// A change of the app, from the wish to its release. The fields stand in the Python's order, which its files keep.
#[derive(Debug)]
pub struct DevTask {
    pub id: String,
    pub request: String,
    pub repo: String,
    pub issue_number: Option<i64>,
    pub branch: String,
    pub worktree: String,
    pub stage: String,
    pub pr_number: Option<i64>,
    pub pr_url: String,
    pub summary: String,
    pub test_result: String,
    pub version: String,
    pub error: String,
    pub updated_ts: f64,
    pub title: String,
    /// What he has added since the running turn began.
    pub waiting: Vec<String>,
    /// What the running turn was given of it: it waits again when that turn comes to nothing.
    pub given: Vec<String>,
    /// All that he has added since his first words.
    pub said: Vec<String>,
    /// The commit that is under review, or was last.
    pub reviewed: String,
    /// Faults that the reviewers have named and its implementer has not been given yet.
    pub found: Vec<String>,
    /// Those that the running turn was given: they wait again when it comes to nothing.
    pub handed: Vec<String>,
    /// Its implementer has been given the faults of a review: he is asked next, without another review.
    pub mended: bool,
    /// Faults that its implementer has not mended, and why.
    pub left: Vec<String>,
    /// It has not said which it has mended.
    pub unaccounted: bool,
    /// Nobody could review it, and the question to him says so.
    pub unchecked: bool,
    /// The task this one waits for, when both change the same thing.
    pub after: String,
    /// Other tasks that want the same: closed when this one is applied.
    pub twins: Vec<String>,
    /// Those of its twins that the question he said yes to has named, each as it was then (``coordinator.proposal``).
    pub closes: IndexMap<String, Vec<Value>>,
    /// The main commit its pull request was last repaired against.
    pub repaired_on: String,
    pub repairs: u32,
    /// Turns begun after the first.
    pub round: u32,
    /// Immutable proposal he was asked about, including any mending.
    pub approval_head: String,
    /// Only pr_refresh can advance the approved branch without another decision.
    pub refreshed_head: String,
    /// Every commit that pr_refresh has made of it: GitHub may show an earlier one for a moment.
    pub heads: Vec<String>,
    pub approved_at: f64,
    /// GitHub was asked to merge it, and has neither refused nor been seen to have done it.
    pub merge_requested: bool,
    /// GitHub has shown it merged. Nothing that it shows later takes that back.
    pub merge_seen: bool,
    /// Since when it waits to hear what has come of the merge.
    pub merge_since: f64,
    pub merge_attempts: u32,
    pub merge_error: String,
    /// PR mergeCommit, not the (possibly newer) tip of main.
    pub merged_sha: String,
    /// Verified remote tag; version may later name a different app that includes this change.
    pub tag: String,
    pub tag_pushes: u32,
    pub publish_failures: u32,
    pub app_sha: String,
    pub released_at: f64,
    pub rollout: String,
    pub roll_started: bool,
    pub roll_evidence: Map<String, Value>,
    pub trial: String,
    pub pin_latest: bool,
    pub trial_evidence: String,
    pub cleanup: String,
    pub cleanup_reason: String,
    pub bundle: String,
    pub issue_closed: bool,
    pub worktree_removed: bool,
    /// Only a disposable directory made by this task, never the implementation tree.
    pub review_folder: String,
}

/// The loop. Its fields and course come with G23.
#[derive(Debug)]
pub struct DevLoop {}

/// Carries what was published with `git worktree` from the main checkout into a new tree.
///
/// # Errors
/// When a file cannot be copied.
pub async fn copy_native(_checkout: &Path, _worktree: &Path) -> io::Result<()> {
    not_yet("G23", "copy_native")
}

impl DevLoop {
    /// # Errors
    /// When its folder cannot be made.
    pub fn new(_core: &Rc<Core>) -> io::Result<Rc<Self>> {
        not_yet("G23", "DevLoop.__init__")
    }

    /// # Errors
    /// When it cannot be read.
    pub async fn load(&self, _task_id: &str) -> Result<Option<DevTask>, Stop> {
        not_yet("G23", "load")
    }

    /// Writes a task down; `news`: it is stamped as changed now (`_save`).
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn save(&self, _task: &mut DevTask, _news: bool) -> Result<(), Stop> {
        not_yet("G23", "_save")
    }

    /// # Errors
    /// When they cannot be read.
    pub async fn all(&self) -> Result<Vec<DevTask>, Stop> {
        not_yet("G23", "all")
    }

    /// Those the watcher still has to follow.
    ///
    /// # Errors
    /// When they cannot be read.
    pub async fn active(&self) -> Result<Vec<DevTask>, Stop> {
        not_yet("G23", "active")
    }

    /// A wish that may belong to the task `task_id` stays on record until he says where it goes.
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn ask(&self, _request: &str, _task_id: &str) -> Result<DevTask, Stop> {
        not_yet("G23", "ask")
    }

    /// The question `task_id`, answered; `None` when it was answered before.
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn take(&self, _task_id: &str) -> Result<Option<DevTask>, Stop> {
        not_yet("G23", "take")
    }

    /// The task has come to nothing, for `message` (`_fail`).
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn fail(&self, _task: &mut DevTask, _message: &str) -> Result<(), Stop> {
        not_yet("G23", "_fail")
    }

    /// Keeps the task's own files out of its commits (`_exclude`).
    ///
    /// # Errors
    /// When the worktree has no such file.
    pub async fn exclude(&self, _task: &DevTask) -> io::Result<()> {
        not_yet("G23", "_exclude")
    }

    /// # Errors
    /// What GitHub or git raises.
    pub async fn start(&self, _request: &str, _title: Option<&str>, _after: &str) -> Result<DevTask, Stop> {
        not_yet("G23", "start")
    }

    /// Whether it waits for another task (`_held`).
    ///
    /// # Errors
    /// When that task cannot be read.
    pub async fn held(&self, _task: &DevTask) -> Result<bool, Stop> {
        not_yet("G23", "_held")
    }

    /// Makes its worktree and launches its implementer (`_begin`).
    ///
    /// # Errors
    /// What git raises.
    pub async fn begin(&self, _task: DevTask) -> Result<DevTask, Stop> {
        not_yet("G23", "_begin")
    }

    /// The name of the tab of its implementer (`_label`).
    #[must_use]
    pub fn label(&self, _task: &DevTask) -> String {
        not_yet("G23", "_label")
    }

    /// Gives a task more to do; `None` when nothing can be added to it any more.
    ///
    /// # Errors
    /// What launching raises.
    pub async fn follow_up(&self, _task_id: &str, _words: &str) -> Result<Option<DevTask>, Stop> {
        not_yet("G23", "follow_up")
    }

    /// The next turn, in the same conversation, worktree and pull request.
    ///
    /// # Errors
    /// What launching raises.
    pub async fn resume(&self, _task: DevTask, _reason: &str) -> Result<DevTask, Stop> {
        not_yet("G23", "resume")
    }

    /// The tabs there are (`_tabs`); `None` when Rex does not say.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn tabs(&self) -> Result<Option<Vec<Map<String, Value>>>, Stop> {
        not_yet("G23", "_tabs")
    }

    /// What Rex says of the processes of a tab (`_processes`).
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn processes(&self, _session_id: &str) -> Result<Option<Vec<Map<String, Value>>>, Stop> {
        not_yet("G23", "_processes")
    }

    /// Whether no program runs in the tab (`_exited`).
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn exited(&self, _session_id: &str) -> Result<Option<bool>, Stop> {
        not_yet("G23", "_exited")
    }

    /// Closes the tabs whose program has ended and whose task has what came of it on record.
    ///
    /// # Errors
    /// What Rex raises.
    pub async fn tidy(&self) -> Result<usize, Stop> {
        not_yet("G23", "tidy")
    }

    /// The tasks that new words may still belong to.
    ///
    /// # Errors
    /// When they cannot be read.
    pub async fn open_tasks(&self, _prs: &HashMap<i64, Map<String, Value>>) -> Result<Vec<DevTask>, Stop> {
        not_yet("G23", "open_tasks")
    }

    /// # Errors
    /// When they cannot be written.
    pub async fn set_twins(&self, _twins: IndexMap<String, Vec<String>>) -> Result<(), Stop> {
        not_yet("G23", "set_twins")
    }

    /// A change whose pull request is sound after all waits for his decision again.
    ///
    /// # Errors
    /// When it cannot be written.
    pub async fn reopen(&self, _task_id: &str) -> Result<Option<DevTask>, Stop> {
        not_yet("G23", "reopen")
    }

    /// Every open pull request by number; `None` when GitHub cannot be asked.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn open_prs(&self) -> Result<Option<HashMap<i64, Map<String, Value>>>, Stop> {
        not_yet("G23", "open_prs")
    }
}
