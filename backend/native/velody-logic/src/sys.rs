//! The one place where the services beside Python start a task, a thread or a program, and ask for the time and the environment.

use std::fmt;
use std::future::Future;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// A line for the log. A closed stderr must not end the service.
pub fn report(args: fmt::Arguments<'_>) {
    drop(writeln!(io::stderr(), "{args}"));
}

#[expect(clippy::disallowed_methods, reason = "the one env::var read; callers use sys::env_var and see NotUnicode")]
pub fn env_var(name: &str) -> Result<String, std::env::VarError> {
    std::env::var(name)
}

#[expect(clippy::disallowed_methods, reason = "the one tokio child start; callers hold the child and wait for it")]
pub fn tokio_spawn(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    command.spawn()
}

#[expect(clippy::disallowed_methods, reason = "the one tokio task start; callers hold the JoinHandle and await or abort it")]
pub fn task<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(future)
}

/// A task on the loop thread, where the state lives; it need not be `Send`. Only inside a `LocalSet`.
#[expect(clippy::disallowed_methods, reason = "the one loop-thread task start; the caller keeps an owner that hears the task end")]
pub fn local<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + 'static,
    F::Output: 'static,
{
    tokio::task::spawn_local(future)
}

#[expect(clippy::disallowed_methods, reason = "the one blocking-task start; callers await the JoinHandle")]
pub fn blocking<F, T>(work: F) -> tokio::task::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
}

#[expect(clippy::disallowed_methods, reason = "the one named thread start; the logger handle is held and a panic is reported")]
pub fn thread_named(name: &'static str, work: impl FnOnce() + Send + 'static) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.to_owned()).spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
            report(format_args!("thread {name} panicked"));
        }
    })
}

#[expect(clippy::disallowed_methods, reason = "the time that a signature carries is the wall clock's; for waiting there is `Instant`")]
pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// `Path.home()`: `HOME`, or what the system says of this user.
pub fn home_dir() -> std::path::PathBuf {
    std::env::home_dir().unwrap_or_else(|| "/".into())
}

/// Resolve resources from the running installation, never a staging tree used for compilation.
pub fn backend() -> io::Result<std::path::PathBuf> {
    let program = std::env::current_exe()?;
    program
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "backend"))
        .map(Path::to_owned)
        .ok_or_else(|| io::Error::other("program outside backend"))
}

/// The wall clock as Python's `time.time()` tells it. It can be set back; for waiting there is a monotonic clock.
#[expect(clippy::disallowed_methods, reason = "what Python stamps with time.time() is the wall clock's, fraction and all")]
pub fn wall_secs() -> f64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => seconds(since),
        Err(before) => -seconds(before.duration()),
    }
}

fn seconds(elapsed: std::time::Duration) -> f64 {
    // CPython converts the total nanoseconds to a double before dividing, except for whole seconds.
    if elapsed.subsec_nanos() == 0 { elapsed.as_secs() as f64 } else { elapsed.as_nanos() as f64 / 1e9 }
}

/// The folder a path stands in; `.` for a bare name.
fn folder_of(path: &Path) -> &Path {
    path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// A rename that has to survive a power loss: the rename, then the folder is synced.
#[expect(clippy::disallowed_methods, reason = "the one durable rename; callers use sys::rename_file")]
pub fn rename_file(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)?;
    std::fs::File::open(folder_of(to))?.sync_all()
}

/// Writes `bytes` as the file at `path` so that whoever reads finds the old file whole or the new one, also after a crash or a
/// power loss: a new file beside it, written and synced, renamed over it. `mode`: who may read it, `0o600` for what is his alone.
/// Folders are made. For what must be on the disk when this returns. It waits for the disk, which can take a long moment: where
/// nothing may be held up, [`replace_file_unsynced`].
pub fn replace_file(path: &Path, mode: u32, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let folder = folder_of(path);
    std::fs::create_dir_all(folder)?;
    let (temporary, mut file) = loop {
        let mut beside = name.to_owned();
        beside.push(format!(".{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let beside = folder.join(beside);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&beside) {
            Ok(file) => break (beside, file),
            // one that a killed process left behind
            Err(why) if why.kind() == io::ErrorKind::AlreadyExists => {}
            Err(why) => return Err(why),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all()).and_then(|()| rename_file(&temporary, path));
    if written.is_err() {
        drop(std::fs::remove_file(&temporary));
    }
    written
}

/// As [`replace_file`] without waiting for the disk: a reader finds the old file whole or the new one, but after a power loss
/// the new one may not be there. For what is written on a thread that may not be held up and is synced apart, or not at all,
/// as Python's write and `Path.replace`. One writer at a time: the file beside it always has the name `path` with `.tmp`, as in
/// Python, so what a kill left of it is gone with the next write.
pub fn replace_file_unsynced(path: &Path, mode: u32, bytes: &[u8]) -> io::Result<()> {
    replace_file_by(&path.with_extension("tmp"), path, mode, bytes)
}

/// As [`replace_file_unsynced`], for a file beside it that has a name of its own.
#[expect(clippy::disallowed_methods, reason = "the rename that is not to wait for the disk; the other one is rename_file")]
pub fn replace_file_by(temporary: &Path, path: &Path, mode: u32, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(folder_of(path))?;
    match std::fs::remove_file(temporary) {
        Err(why) if why.kind() != io::ErrorKind::NotFound => return Err(why),
        _ => {}
    }
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(temporary)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| std::fs::rename(temporary, path));
    if written.is_err() {
        drop(std::fs::remove_file(temporary));
    }
    written
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn persisted_seconds_round_like_python_time() {
        let at = |nanos| seconds(std::time::Duration::new(1_798_000_000, nanos));
        assert_eq!(at(0), 1_798_000_000.0);
        assert_eq!(at(250_000_000), 1_798_000_000.249_999_8);
        assert_eq!(at(123_456_789), 1_798_000_000.123_456_7);
    }

    /// What a kill left of an earlier write may be longer, and readable by all: nothing of it stays.
    #[test]
    fn a_write_that_was_killed_leaves_nothing_after_the_next() -> io::Result<()> {
        let folder = std::env::temp_dir().join(format!("velody-sys-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        let (path, left) = (folder.join("state.json"), folder.join("state.tmp"));
        std::fs::File::create(&left)?.write_all(b"where he was, and more words than the next state has")?;
        std::fs::set_permissions(&left, std::fs::Permissions::from_mode(0o644))?;
        replace_file_unsynced(&path, 0o600, b"{}")?;
        let names = std::fs::read_dir(&folder)?.map(|one| Ok(one?.file_name())).collect::<io::Result<Vec<_>>>()?;
        let found = (std::fs::read(&path)?, std::fs::metadata(&path)?.permissions().mode() & 0o777, names);
        std::fs::remove_dir_all(&folder)?;
        assert_eq!(found, (b"{}".to_vec(), 0o600, vec!["state.json".into()]));
        Ok(())
    }
}
