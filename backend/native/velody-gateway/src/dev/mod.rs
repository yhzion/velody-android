//! The development loop (G23, G24) and its delivery (G25).

pub mod delivery;
pub mod r#loop;
pub mod merge;

pub use r#loop::{DevLoop, DevTask, Places};
