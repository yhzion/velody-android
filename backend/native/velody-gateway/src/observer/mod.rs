//! The tabs observed (`rex_observer.py`): a thread of its own looks at them, one look after the other (G26, `ingest`), and what the
//! loop asks is read from the database beside it (G27, `view`), as Python does with its thread and `to_thread`. What a look does
//! and how a question is answered is `velody-store`.

pub mod ingest;
pub mod view;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::thread::JoinHandle;

/// The observer.
#[derive(Debug)]
pub struct RexObserver {
    db: Arc<PathBuf>,
    /// Dropped with the observer: the thread ends at its next pause.
    _stop: SyncSender<()>,
    /// Not waited for, as Python's daemon thread is not: a look may stand in `rex` or a model for a minute.
    _thread: JoinHandle<()>,
}
