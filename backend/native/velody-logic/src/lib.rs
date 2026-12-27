//! What the Python backend works out, apart from Python. No Python here, so the queue service uses it too.
pub mod consent;
pub mod cues;
pub mod figures;
#[cfg(feature = "line")]
pub mod line;
pub mod memory;
pub mod phrases;
pub mod py;
pub mod roles;
#[cfg(feature = "line")]
pub mod sys;
