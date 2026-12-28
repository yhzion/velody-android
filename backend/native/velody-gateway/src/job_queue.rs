//! G20, the queue client's course (`job_queue.py`). Needs O12.

use std::path::PathBuf;
use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::passed::{QueueAnswer, QueueHands};

/// The client of the job queue. Its fields and course come with G20.
#[derive(Debug)]
pub struct JobQueue {}

impl JobQueue {
    #[must_use]
    pub fn new(_state: PathBuf, _port: u16) -> Rc<Self> {
        not_yet("G20", "JobQueue.__init__")
    }

    #[must_use]
    pub fn jobs(&self) -> Vec<Map<String, Value>> {
        not_yet("G20", "jobs")
    }

    #[must_use]
    pub fn taken_back(&self, _id: &str) -> bool {
        not_yet("G20", "taken_back")
    }

    #[must_use]
    pub fn pending(&self, _device: &str) -> Vec<Map<String, Value>> {
        not_yet("G20", "pending")
    }

    #[must_use]
    pub fn waits(&self, _key: &str) -> bool {
        not_yet("G20", "waits")
    }

    #[must_use]
    pub fn making(&self, _device: &str, _kind: &str) -> bool {
        not_yet("G20", "making")
    }

    #[must_use]
    pub fn unseen(&self, _device: &str) -> Vec<Map<String, Value>> {
        not_yet("G20", "unseen")
    }

    /// # Errors
    /// When it cannot be written down.
    pub async fn stop(&self, _id: &str) -> Result<(), Stop> {
        not_yet("G20", "stop")
    }

    pub fn look_again(&self, _id: &str) {
        not_yet("G20", "look_again")
    }

    /// The stops that wait are sent: the answer for each job.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn send_stops(&self) -> Result<Vec<(String, QueueAnswer)>, Stop> {
        not_yet("G20", "send_stops")
    }

    #[must_use]
    pub fn pills(&self, _device: &str) -> Vec<Map<String, Value>> {
        not_yet("G20", "pills")
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn inspect(&self, _id: &str) -> Result<Option<Map<String, Value>>, Stop> {
        not_yet("G20", "inspect")
    }

    /// Takes the queue's news, for as long as the gateway lives.
    ///
    /// # Errors
    /// What ends it.
    pub async fn run(&self, _hands: QueueHands) -> Result<(), Stop> {
        not_yet("G20", "run")
    }

    /// Hands an order in: the queue's answer, or "unavailable" after six seconds while it goes on trying.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn submit(&self, _order: Map<String, Value>) -> Result<QueueAnswer, Stop> {
        not_yet("G20", "submit")
    }

    pub fn told(&self, _id: &str, _episode: &str, _order_no: i64) {
        not_yet("G20", "told")
    }

    pub fn forget(&self, _key: &str) {
        not_yet("G20", "forget")
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn cancel(&self, _id: &str) -> Result<QueueAnswer, Stop> {
        not_yet("G20", "cancel")
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn approve(&self, _id: &str, _n: i64, _hash: &str) -> Result<QueueAnswer, Stop> {
        not_yet("G20", "approve")
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn decline(&self, _id: &str, _n: i64) -> Result<QueueAnswer, Stop> {
        not_yet("G20", "decline")
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn resolve(&self, _id: &str, _n: i64, _answer: &str) -> Result<QueueAnswer, Stop> {
        not_yet("G20", "resolve")
    }
}
