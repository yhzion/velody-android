//! G27, tabs observed: what the loop asks of them (the rest of `rex_observer.py`). Each question is read from the database off the
//! loop, also while a look at the tabs is under way.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value};
use velody_logic::sys;
use velody_serve::Stop;
use velody_store::rex_observer::{self as tabs, Failed};

use crate::observer::RexObserver;

impl RexObserver {
    /// `asyncio.to_thread(read)`
    async fn read<T: Send + 'static>(&self, read: impl FnOnce(&Path) -> Result<T, Failed> + Send + 'static) -> Result<T, Stop> {
        let db: Arc<PathBuf> = Arc::clone(&self.db);
        Ok(sys::blocking(move || read(&db)).await??)
    }

    /// One line for each tab, the latest first.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub async fn tab_brief(&self, limit: usize) -> Result<Vec<String>, Stop> {
        self.read(move |db| tabs::tab_brief(db, limit)).await
    }

    /// The tabs whose agent waits for him.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub async fn waiting_decisions(&self) -> Result<Vec<Map<String, Value>>, Stop> {
        self.read(tabs::waiting_decisions).await
    }

    /// What is known of the tab nearest to `query`, "" when none is.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub async fn tab_document(&self, query: &str) -> Result<String, Stop> {
        let query = query.to_owned();
        self.read(move |db| tabs::tab_document(db, &query)).await
    }
}
