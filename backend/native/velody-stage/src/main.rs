#![forbid(unsafe_code)]
mod answer;
mod ask;
mod between;
mod board;
mod cast;
mod concept;
mod config;
#[cfg(test)]
mod course_line;
#[cfg(test)]
mod course_tests;
mod dance;
mod direction;
mod eyes;
mod files;
mod finder;
mod foresight;
mod gate;
mod hands;
mod hooks;
mod http;
mod lesson;
mod links;
mod locate;
mod lookup;
mod loop_thread;
mod maps;
mod models;
mod ofm;
mod painter;
mod paper;
mod performance;
mod serve;
mod signed;
mod simready;
mod solids;
mod songs;
mod state;
mod streams;
mod studio;
mod surfaces;
mod table;
#[cfg(feature = "test-hooks")]
mod test_hooks;
mod tiles;
mod websocket;

use config::Config;
use loop_thread::Loop;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::process::ExitCode;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{Semaphore, TryAcquireError};
use tokio::task::JoinHandle;
use velody_logic::sys;

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("prepare-finder") {
        return match Config::load() {
            Ok(config) => finder::prepare::main(&config.data),
            Err(error) => {
                sys::report(format_args!("velody-stage: {error}"));
                ExitCode::FAILURE
            }
        };
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Not the request, the configuration entries, or the contents of any secret file.
            sys::report(format_args!("velody-stage: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// The runtime of the files and of the sockets' opening; state lives on the loop thread.
fn files_runtime() -> io::Result<Runtime> {
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).max_blocking_threads(112).enable_all().build()
}

fn run() -> io::Result<()> {
    velody_serve::journal::init(false).map_err(io::Error::other)?;
    let config = Arc::new(Config::load()?);
    simready::start(&config);
    let runtime = files_runtime()?;
    let mut stage = Loop::start(Arc::clone(&config))?;
    let result = runtime.block_on(async {
        // As with the Python director, SIGTERM ends the process directly, even if the loop is stuck.
        let mut interrupt = signal(SignalKind::interrupt())?;
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, config.port)).await?;
        let port = listener.local_addr()?.port();
        {
            use io::Write;
            writeln!(io::stderr(), "stage on :{port}")?;
        }
        tokio::select! {
            _ = interrupt.recv() => Ok(()),
            _ = http::serve(listener, Arc::clone(&config), stage.to_loop.clone()) => Err(io::Error::other("listener ended")),
            _ = &mut stage.ended => Err(io::Error::other("the loop thread ended")),
        }
    });
    stage.end();
    // A stuck filesystem operation must not keep the exited listener alive.
    runtime.shutdown_background();
    result
}

/// No blocking queue: a slot belongs to the I/O until it ends, not to the caller.
fn blocking<T: Send + 'static>(
    slots: &'static Semaphore,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<JoinHandle<T>, TryAcquireError> {
    let permit = slots.try_acquire()?;
    Ok(sys::blocking(move || {
        let _permit = permit;
        work()
    }))
}

#[cfg(test)]
mod tests;
