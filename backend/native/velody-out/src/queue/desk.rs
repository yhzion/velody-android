//! The outbox file and what is held of it. A version before this one may have written the file and may read it again: it is read
//! and written byte for byte, and replaced whole, so that a crash leaves one that both can read.

use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use velody_logic::job_queue::{Book, Changes, Document, Table};
use velody_logic::sys;

/// `_load`: the outbox of the file; a fresh one where there is none. A file that is no outbox is set aside as `.bad`.
pub fn load(path: &Path) -> io::Result<Document> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(Document::fresh()),
        Err(why) => return Err(why),
    };
    match Document::read(&bytes) {
        Some(data) => Ok(data),
        None => {
            sys::rename_file(path, &path.with_extension("bad"))?;
            Ok(Document::fresh())
        }
    }
}

/// `_save`.
pub fn save(path: &Path, data: &Document) -> io::Result<()> {
    sys::replace_file(path, 0o600, data.encode().as_bytes())
}

#[derive(Debug, thiserror::Error)]
pub enum DiskError {
    /// An update of the outbox did not reach durable storage.
    #[error("the outbox did not reach the disk: {0}")]
    Disk(#[from] io::Error),
    #[error("the outbox has not been read")]
    Unread,
}

/// The [`Book`] and its file. Writes take turns, apart from whatever else goes on: what he takes back is written while the queue
/// hangs.
pub struct Desk {
    path: Arc<PathBuf>,
    book: Mutex<Book>,
    writing: Arc<tokio::sync::Mutex<()>>,
}

impl Desk {
    pub fn new(path: PathBuf) -> Self {
        Self { path: Arc::new(path), book: Mutex::default(), writing: Arc::default() }
    }

    /// The book, for a look or a note in memory. Never held over an await.
    pub fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the file, unless it has been read.
    pub async fn load(&self) -> io::Result<()> {
        let _turn = self.writing.lock().await;
        if self.book().data.is_none() {
            let path = Arc::clone(&self.path);
            let data = sys::blocking(move || load(&path)).await.map_err(io::Error::other)??;
            self.book().data = Some(data);
        }
        Ok(())
    }

    /// `_keep`: the changes, with what he has taken back noted, written; only then does the book hold them. When nothing can be
    /// written the book stays as it was. `keep(Changes::default())` writes the notes alone.
    pub async fn keep(&self, changes: Changes) -> Result<(), DiskError> {
        let turn = Arc::clone(&self.writing).lock_owned().await;
        self.write(turn, changes).await
    }

    /// `_map`: one row of a table set, or taken out with `None`.
    pub async fn map(&self, table: Table, key: &str, row: Option<Value>) -> Result<(), DiskError> {
        let turn = Arc::clone(&self.writing).lock_owned().await;
        let rows = self.book().data.as_ref().ok_or(DiskError::Unread)?.with_row(table, key, row);
        self.write(turn, Changes { tables: vec![(table, rows)], ..Changes::default() }).await
    }

    async fn write(&self, turn: tokio::sync::OwnedMutexGuard<()>, changes: Changes) -> Result<(), DiskError> {
        let data = {
            let book = self.book();
            let mut data = book.data.clone().ok_or(DiskError::Unread)?;
            data.change(changes);
            book.noted(data)
        };
        let path = Arc::clone(&self.path);
        // The turn goes with the write: a caller that is cancelled leaves a write that the next one still waits for.
        let (written, data, _turn) = sys::blocking(move || (save(&path, &data), data, turn)).await.map_err(io::Error::other)?;
        written?;
        self.book().data = Some(data);
        Ok(())
    }
}
