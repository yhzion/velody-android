//! The tabs observed (`rex_observer.py`, G26 and G27), in a thread of its own that the loop talks to by messages.

pub mod ingest;
pub mod view;

/// The observer. Its fields and course come with G26.
#[derive(Debug)]
pub struct RexObserver {}
