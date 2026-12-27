//! The bridge the phone reads: dependency health and cached music. `velody-bridge HOST PORT`, else `VELODY_HOST` and `VELODY_PORT`.
#![forbid(unsafe_code)]
mod health;
mod http;
mod media;

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::timeout;

type Log = mpsc::SyncSender<(bool, String)>;

fn main() -> ExitCode {
    let Ok(log) = logger() else { return ExitCode::FAILURE };
    let panics = log.clone();
    std::panic::set_hook(Box::new(move |panic| log_line(&panics, true, panic.to_string())));
    let Ok(runtime) = tokio::runtime::Runtime::new() else { return ExitCode::FAILURE };
    let code = runtime.block_on(run(&log));
    if let Err(error) = &code {
        log_line(&log, true, error.to_string());
    }
    // A kernel I/O call that never returns must not hold up process exit.
    runtime.shutdown_background();
    if code.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

async fn run(log: &Log) -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let host = args.next().or_else(|| std::env::var("VELODY_HOST").ok()).unwrap_or_default();
    let address = if host.is_empty() { "0.0.0.0" } else { &host };
    let port: u16 =
        args.next().or_else(|| std::env::var("VELODY_PORT").ok()).unwrap_or_else(|| "8120".into()).parse().map_err(io::Error::other)?;
    let (listener, config) = timeout(Duration::from_secs(10), async {
        let config = spawn_blocking(health::Config::from_env).await.map_err(io::Error::other)?;
        TcpListener::bind((address, port)).await.map(|listener| (listener, config))
    })
    .await??;
    let mut stop = signal(SignalKind::interrupt())?;
    log_line(log, false, format!("velody bridge listening on http://{address}:{port}"));
    // As today, Ctrl-C ends the service where it stands. SIGTERM keeps its default action.
    // If the accepting task ends instead, even by panic, exit nonzero so systemd restarts it.
    tokio::select! {
        biased;
        _ = tokio::spawn(http::serve(listener, Arc::new(config), log.clone())) => Err(io::Error::other("listener task ended")),
        _ = stop.recv() => Ok(()),
    }
}

fn log_line(log: &Log, error: bool, line: String) {
    log.try_send((error, line)).ok();
}

fn logger() -> io::Result<Log> {
    let (send, recv) = mpsc::sync_channel::<(bool, String)>(8);
    // Use owned descriptors, not the stdio locks (including stdout's lock at process exit).
    let file = |fd: std::os::fd::BorrowedFd<'_>| fd.try_clone_to_owned().ok().map(File::from);
    let (mut out, mut err) = (file(io::stdout().as_fd()), file(io::stderr().as_fd()));
    std::thread::Builder::new().spawn(move || {
        while let Ok((error, line)) = recv.recv() {
            if let Some(dest) = if error { &mut err } else { &mut out } {
                writeln!(dest, "{line}").ok();
            }
        }
    })?;
    Ok(send)
}

// No queue of disk jobs: the slot belongs to the syscall, even if its caller goes away.
fn blocking<T: Send + 'static>(slots: &'static Semaphore, job: impl FnOnce() -> T + Send + 'static) -> io::Result<JoinHandle<T>> {
    let permit = slots.try_acquire().map_err(io::Error::other)?;
    Ok(spawn_blocking(move || {
        let _permit = permit;
        job()
    }))
}
