//! G27, tabs observed: flows, documents, briefs (the rest of `rex_observer.py`). Needs `ingest` (G26).

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::observer::RexObserver;

impl RexObserver {
    /// One line for each tab, the latest first.
    ///
    /// # Errors
    /// When the observer does not answer.
    pub async fn tab_brief(&self, _limit: usize) -> Result<Vec<String>, Stop> {
        not_yet("G27", "tab_brief")
    }

    /// The tabs whose agent waits for him.
    ///
    /// # Errors
    /// When the observer does not answer.
    pub async fn waiting_decisions(&self) -> Result<Vec<Map<String, Value>>, Stop> {
        not_yet("G27", "waiting_decisions")
    }

    /// What is known of the tab nearest to `query`, "" when none is.
    ///
    /// # Errors
    /// When the observer does not answer.
    pub async fn tab_document(&self, _query: &str) -> Result<String, Stop> {
        not_yet("G27", "tab_document")
    }
}
