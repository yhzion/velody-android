//! What `stage/lookup.py` and the web tools of `agent_reach.py` ask of the web: search, pages and strangers. What the answers mean
//! stands in `velody_logic::{lookup, agent_reach}`.

mod charset;
mod lookups;
mod reach;

pub use lookups::{Lookups, Remembered, WebError, fetch, json};
pub use reach::{ReachError, Web};
