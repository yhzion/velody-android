#![forbid(unsafe_code)]

pub mod auth;
pub mod backup;
pub mod config;
pub mod db;
pub mod degraded;
pub mod helpers;
mod http;
mod keep;
mod launch;
pub mod restore;
pub mod sched;
pub mod server;
mod settle;
mod stop;
pub mod store;
mod strays;
pub mod sys;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;
#[cfg(test)]
#[path = "../tests/support/watch.rs"]
mod test_watch;
