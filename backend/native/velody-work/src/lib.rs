//! Programs and scheduled tasks shared by the servers and the command dispatcher.

#![forbid(unsafe_code)]

pub mod dance;
pub mod dances;
pub mod premium_night;
pub mod premium_scout;
pub mod tidy;

pub fn backend() -> std::io::Result<std::path::PathBuf> {
    let program = std::env::current_exe()?;
    program
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "backend"))
        .map(std::path::Path::to_owned)
        .ok_or_else(|| std::io::Error::other("worker outside backend"))
}
