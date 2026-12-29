//! The one place a forbidden system call is made. Each wrapper names the failure it
//! stops and is the single function every caller uses instead (guards/rust-clippy.toml).

use std::fmt;
use std::future::Future;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output};
use std::time::{Duration, Instant};

/// One operator line on stderr. A failed write (EPIPE, full tmpfs) is dropped: eprintln!
/// panicked there and killed the service with exit 101.
pub fn report(args: fmt::Arguments<'_>) {
    drop(writeln!(io::stderr(), "{args}"));
}

/// One protocol line on stdout, with the write error handed to the caller.
pub fn stdout_line(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{text}")?;
    out.flush()
}

/// The one wall-clock reading: signatures and stored stamps use this; deadlines use
/// Instant.
#[expect(
    clippy::disallowed_methods,
    reason = "the one wall-clock read of the service; callers use sys::now_secs"
)]
pub fn now_secs() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    i64::try_from(since.map_or(0, |d| d.as_secs())).unwrap_or(i64::MAX)
}

/// The one environment read that keeps VarError::NotUnicode visible.
#[expect(
    clippy::disallowed_methods,
    reason = "the one env::var read; callers use sys::env_var and see NotUnicode"
)]
pub fn env_var(name: &str) -> Result<String, std::env::VarError> {
    std::env::var(name)
}

/// The one chosen exit: main and its helpers end here.
#[expect(
    clippy::exit,
    clippy::disallowed_methods,
    reason = "the one process exit; main and its helpers return a chosen code through it"
)]
pub fn exit(code: i32) -> ! {
    std::process::exit(code)
}

/// The one blocking pause; a runtime thread uses tokio::time::sleep instead.
#[expect(
    clippy::disallowed_methods,
    reason = "the one blocking pause; callers use sys::sleep"
)]
pub fn sleep(duration: Duration) {
    std::thread::sleep(duration);
}

/// A thread that is held and whose death is logged (upkeep died of a slice panic
/// and nobody heard).
#[expect(
    clippy::disallowed_methods,
    reason = "the one thread start; callers hold the JoinHandle and sys::thread logs a panic"
)]
pub fn thread_named<T: Send + 'static>(
    name: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<std::thread::JoinHandle<T>> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(
            move || match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
                Ok(value) => value,
                Err(payload) => {
                    report(format_args!("thread {name} panicked"));
                    std::panic::resume_unwind(payload)
                }
            },
        )
}

/// A thread without a name of its own.
pub fn thread<T: Send + 'static>(
    name: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<std::thread::JoinHandle<T>> {
    thread_named(name, work)
}

/// A tokio task that the caller holds and awaits or aborts; its panic is heard by the
/// holder's JoinError.
#[expect(
    clippy::disallowed_methods,
    reason = "the one tokio task start; callers hold the JoinHandle and await or abort it"
)]
pub fn task<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(future)
}

/// A blocking task the caller awaits; its JoinError reaches the caller.
#[expect(
    clippy::disallowed_methods,
    reason = "the one blocking-task start; callers await the JoinHandle"
)]
pub fn blocking<F, T>(work: F) -> tokio::task::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
}

/// Start a std child and return it to be held and waited for.
#[expect(
    clippy::disallowed_methods,
    reason = "the one std child start; callers hold and wait for it"
)]
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    command.spawn()
}

/// Wait for a std child without a bound; callers use capture_within where a bound matters.
#[expect(
    clippy::disallowed_methods,
    reason = "the one bounded std child wait; callers use sys::status"
)]
pub fn status(command: &mut Command) -> io::Result<ExitStatus> {
    command.status()
}

/// Run a std child and collect its output; tests and fixtures use this.
#[expect(
    clippy::disallowed_methods,
    reason = "the one std child output wait; callers use sys::output"
)]
pub fn output(command: &mut Command) -> io::Result<Output> {
    command.output()
}

/// Start a tokio child and return it to be held and waited for.
#[expect(
    clippy::disallowed_methods,
    reason = "the one tokio child start; callers hold and wait for it"
)]
pub fn tokio_spawn(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    command.spawn()
}

/// Wait for a tokio child; the caller wraps it in tokio::time::timeout.
#[expect(
    clippy::disallowed_methods,
    reason = "the one tokio child status wait; callers wrap it in a timeout"
)]
pub async fn tokio_status(command: &mut tokio::process::Command) -> io::Result<ExitStatus> {
    command.status().await
}

/// Wait for a tokio child and collect its output; the caller wraps it in a timeout.
#[expect(
    clippy::disallowed_methods,
    reason = "the one tokio child output wait; callers wrap it in a timeout"
)]
pub async fn tokio_output(command: &mut tokio::process::Command) -> io::Result<Output> {
    command.output().await
}

/// The longest answer of `systemctl` that is read: several thousand `list-units` rows.
pub(crate) const MAX_ANSWER: u64 = 4 * 1024 * 1024;

/// The stdout of a child, read to `MAX_ANSWER` and no further; its stderr is discarded. On
/// overflow, timeout or a cancelled caller the child is killed as it is dropped and reaped
/// by the runtime: one that cannot end yet holds nobody up.
pub(crate) async fn tokio_bounded_output(
    command: &mut tokio::process::Command,
    time_limit: Duration,
) -> io::Result<(ExitStatus, Vec<u8>)> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = tokio_spawn(command)?;
    let result = tokio::time::timeout(time_limit, async {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("stdout is not piped"))?;
        let mut stdout = stdout.take(MAX_ANSWER.saturating_add(1));
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).await?;
        if stdout.limit() == 0 {
            return Err(io::Error::other(format!(
                "stdout exceeds {MAX_ANSWER} bytes"
            )));
        }
        Ok((child.wait().await?, bytes))
    })
    .await;
    result.unwrap_or_else(|_| {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("no answer in {time_limit:?}"),
        ))
    })
}

/// Run a std child with stdout captured, kill and reap it at the limit, and return its
/// stdout on success; `None` is no answer within the bound (systemctl hung shutdown) or
/// one longer than `MAX_ANSWER`.
pub fn capture_within(command: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    let mut child = spawn(command).ok()?;
    let out = child.stdout.take()?;
    let reader = thread("capture", move || {
        let mut buf = Vec::new();
        drop(out.take(MAX_ANSWER.saturating_add(1)).read_to_end(&mut buf));
        buf
    })
    .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let buf = reader.join().ok()?;
                let whole = u64::try_from(buf.len()).is_ok_and(|len| len <= MAX_ANSWER);
                return (whole && status.success()).then_some(buf);
            }
            Ok(None) if start.elapsed() < limit => sleep(Duration::from_millis(20)),
            _ => {
                drop(child.kill());
                drop(child.wait());
                drop(reader.join());
                return None;
            }
        }
    }
}

/// A write that has to survive a power loss: write, fsync the file, fsync its folder
/// (an unsynced write vanished).
pub fn write_file(path: impl AsRef<Path>, data: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(data.as_ref())?;
    file.sync_all()?;
    if let Some(parent) = path.parent() {
        crate::helpers::sync_dir(parent)?;
    }
    Ok(())
}

/// A rename that has to survive a power loss: rename and fsync both folders
/// (an unsynced rename was lost).
#[expect(
    clippy::disallowed_methods,
    reason = "the one durable rename; every caller uses sys::rename_file"
)]
pub fn rename_file(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    let (from, to) = (from.as_ref(), to.as_ref());
    std::fs::rename(from, to)?;
    if let Some(parent) = from.parent() {
        crate::helpers::sync_dir(parent)?;
    }
    if let Some(parent) = to.parent()
        && from.parent() != Some(parent)
    {
        crate::helpers::sync_dir(parent)?;
    }
    Ok(())
}
