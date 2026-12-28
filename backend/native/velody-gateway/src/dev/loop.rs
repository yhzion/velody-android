//! G23, the development loop: start, tabs, implementer (`dev_loop.py`). Needs O3; `merge` (G24) and `delivery` (G25)
//! with it.

use indexmap::IndexMap;
use serde_json::{Map, Value};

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
