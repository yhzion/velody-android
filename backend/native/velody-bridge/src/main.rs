//! The bridge the phone reads: dependency health and cached music. `velody-bridge HOST PORT`, else `VELODY_HOST` and `VELODY_PORT`.
#![forbid(unsafe_code)]
mod health;
mod http;
mod media;

use std::fs::File;
use std::io::{self, Write};
use std::mem::ManuallyDrop;
use std::os::fd::AsFd;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use velody_logic::sys;

type Log = mpsc::SyncSender<(bool, String)>;

fn main() -> ExitCode {
    let (log, written) = match logger() {
        Ok(made) => made,
        Err(error) => {
            sys::report(format_args!("velody-bridge: no logger thread: {error}"));
            return ExitCode::FAILURE;
        }
    };
    let panics = log.clone();
    std::panic::set_hook(Box::new(move |panic| log_line(&panics, true, panic.to_string())));
    // Every way out ends below, so that why is in the journal.
    let code = match catch_unwind(AssertUnwindSafe(|| serve(&log))) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(error)) => {
            log_line(&log, true, error.to_string());
            ExitCode::FAILURE
        }
        // The hook has said why; 101 is the code of a panic.
        Err(_) => ExitCode::from(101),
    };
    // With no sender left the logger writes what it holds and ends.
    drop(std::panic::take_hook());
    drop(log);
    // A full pipe holds the logger, never the end.
    match written.recv_timeout(Duration::from_millis(200)) {
        Ok(()) | Err(_) => {}
    }
    code
}

fn serve(log: &Log) -> io::Result<()> {
    let runtime = Runtime::new().map_err(|error| io::Error::other(format!("velody-bridge: no runtime: {error}")))?;
    // Never dropped: a kernel I/O call that never returns must not hold up process exit.
    let runtime = ManuallyDrop::new(runtime);
    runtime.block_on(run(log))
}

async fn run(log: &Log) -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let host = args.next().or_else(|| sys::env_var("VELODY_HOST").ok()).unwrap_or_default();
    let address = if host.is_empty() { "0.0.0.0" } else { &host };
    let port: u16 =
        args.next().or_else(|| sys::env_var("VELODY_PORT").ok()).unwrap_or_else(|| "8120".into()).parse().map_err(io::Error::other)?;
    let (listener, config) = timeout(Duration::from_secs(10), async {
        let config = sys::blocking(health::Config::from_env).await.map_err(io::Error::other)?;
        TcpListener::bind((address, port)).await.map(|listener| (listener, config))
    })
    .await??;
    let mut stop = signal(SignalKind::interrupt())?;
    log_line(log, false, format!("velody bridge listening on http://{address}:{port}"));
    // As today, Ctrl-C ends the service where it stands. SIGTERM keeps its default action.
    // If the accepting task ends instead, even by panic, exit nonzero so systemd restarts it.
    tokio::select! {
        biased;
        _ = http::serve(listener, Arc::new(config), log.clone()) => Err(io::Error::other("listener task ended")),
        _ = stop.recv() => Ok(()),
    }
}

fn log_line(log: &Log, error: bool, line: String) {
    drop(log.try_send((error, line)));
}

/// The second value hears the logger end.
fn logger() -> io::Result<(Log, mpsc::Receiver<()>)> {
    let (send, recv) = mpsc::sync_channel::<(bool, String)>(8);
    let (ended, written) = mpsc::sync_channel::<()>(0);
    // Use owned descriptors, not the stdio locks (including stdout's lock at process exit).
    let file = |fd: std::os::fd::BorrowedFd<'_>| fd.try_clone_to_owned().ok().map(File::from);
    let (mut out, mut err) = (file(io::stdout().as_fd()), file(io::stderr().as_fd()));
    sys::thread_named("logger", move || {
        let _ended = ended;
        while let Ok((error, line)) = recv.recv() {
            if let Some(dest) = if error { &mut err } else { &mut out } {
                drop(writeln!(dest, "{line}"));
            }
        }
    })?;
    Ok((send, written))
}

// No queue of disk jobs: the slot belongs to the syscall, even if its caller goes away.
fn blocking<T: Send + 'static>(slots: &'static Semaphore, job: impl FnOnce() -> T + Send + 'static) -> io::Result<JoinHandle<T>> {
    let permit = slots.try_acquire().map_err(io::Error::other)?;
    Ok(sys::blocking(move || {
        let _permit = permit;
        job()
    }))
}

#[cfg(test)]
mod guard_startup {
    use super::*;
    use std::process::Stdio;
    use tokio::process::Command;

    const CHILD: &str = "VELODY_BRIDGE_TEST_EMPTY_HOST_CHILD";
    const TEST: &str = "guard_startup::an_empty_host_can_start_the_listener";

    async fn listener_started() -> bool {
        let (log, records) = mpsc::sync_channel(8);
        let startup = sys::blocking(move || records.recv_timeout(Duration::from_secs(2)).is_ok());
        tokio::select! {
            _ = run(&log) => false,
            started = startup => started.unwrap_or(false),
        }
    }

    #[tokio::test]
    async fn an_empty_host_can_start_the_listener() {
        if std::env::var_os(CHILD).is_some() && std::env::args().nth(1).as_deref() == Some("") {
            let started = listener_started().await;
            // Libtest can leave its status prefix on the current output line.
            writeln!(io::stdout(), "\nbridge listening: {started}").expect("write listener result to parent");
            return;
        }
        // The first two exact libtest filters also supply bridge's HOST and PORT.
        // Only the third filter selects a test; port zero lets the OS allocate a socket.
        let mut command = Command::new(std::env::current_exe().expect("test executable path"));
        command
            .args(["", "0", "--exact", TEST])
            .env(CHILD, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = sys::tokio_spawn(&mut command).expect("start isolated bridge test");
        let output = timeout(Duration::from_secs(3), child.wait_with_output()).await;
        let started = output.ok().and_then(Result::ok).map(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).lines().any(|line| line == "bridge listening: true")
        });
        assert_eq!(started, Some(true), "an empty host must start a listening bridge");
    }
}
