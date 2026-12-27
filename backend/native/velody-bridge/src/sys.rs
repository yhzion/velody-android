//! The one place the bridge makes a forbidden system call; each wrapper names the failure.

use std::fmt;
use std::future::Future;
use std::io::{self, Write};

pub(crate) fn report(args: fmt::Arguments<'_>) {
    drop(writeln!(io::stderr(), "{args}"));
}

#[expect(clippy::disallowed_methods, reason = "the one env::var read; callers use sys::env_var and see NotUnicode")]
pub(crate) fn env_var(name: &str) -> Result<String, std::env::VarError> {
    std::env::var(name)
}

#[expect(clippy::disallowed_methods, reason = "the one tokio child start; callers hold the child and wait for it")]
pub(crate) fn tokio_spawn(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    command.spawn()
}

#[expect(clippy::disallowed_methods, reason = "the one tokio task start; callers hold the JoinHandle and await or abort it")]
pub(crate) fn task<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(future)
}

#[expect(clippy::disallowed_methods, reason = "the one blocking-task start; callers await the JoinHandle")]
pub(crate) fn blocking<F, T>(work: F) -> tokio::task::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
}

#[expect(clippy::disallowed_methods, reason = "the one named thread start; the logger handle is held and a panic is reported")]
pub(crate) fn thread_named(name: &'static str, work: impl FnOnce() + Send + 'static) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.to_owned()).spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
            report(format_args!("thread {name} panicked"));
        }
    })
}
