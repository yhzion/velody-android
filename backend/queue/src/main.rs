#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;
use velody_queue::auth::{NONCE_CAPACITY, NonceCache, derive_key};
use velody_queue::config::{Config, Settings};
use velody_queue::db;
use velody_queue::helpers;
use velody_queue::restore;
use velody_queue::sched::{self, Runner};
use velody_queue::server::{AppState, DRAIN_BOUND, PRE_AUTH_WAIT, serve};

/// What the operator can do about an exit code of the start.
fn advice(code: i32) -> &'static str {
    match code {
        3 => {
            "start a binary that knows this schema, or restore the backup from before the migration"
        }
        4 => "free the port or set VELODY_QUEUE_PORT, then start again",
        5 => "stop the other instance, or wait until it has ended, then start again",
        _ => {
            "check path, permissions, free space and other programs on the queue files; start again"
        }
    }
}

/// One log line: what failed, where, what the system said, what to do; then the end.
fn fail(code: i32, what: impl std::fmt::Display, err: impl std::fmt::Display) -> ! {
    tracing::error!("{what}: {err}; {}", advice(code));
    velody_queue::sys::exit(code)
}

fn init_logging() {
    let mut filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    if let Ok(directive) = "hyper=off".parse() {
        filter = filter.add_directive(directive);
    }
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .log_internal_errors(false)
        .init();
}

/// Signals are the first act: the first `SIGTERM` or `SIGINT` sets `stopping` and wakes the
/// accept loop; later ones change nothing. The task is held and ended with the service.
fn install_signals(
    stopping: Arc<AtomicBool>,
    shutdown: Arc<Notify>,
) -> Result<tokio::task::JoinHandle<()>, std::io::Error> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(velody_queue::sys::task(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        stopping.store(true, Ordering::SeqCst);
        shutdown.notify_one();
    }))
}

/// `velody-queue claim|exit-record <folder>` is a helper of a unit (4.2): no runtime, no
/// database, and of the configuration only a test's (`VELODY_QUEUE_TEST_CONFIG`).
fn main() {
    let mut args = std::env::args_os().skip(1);
    if let Some(mode) = args.next() {
        match mode.to_str() {
            Some(mode @ ("claim" | "exit-record")) => {
                let Some(folder) = args.next() else {
                    velody_queue::sys::report(format_args!(
                        "usage: velody-queue {mode} <attempt folder>"
                    ));
                    velody_queue::sys::exit(2);
                };
                velody_queue::sys::exit(helpers::run(mode, folder.as_ref()));
            }
            Some("restore") => {
                let arg = args.next();
                if args.next().is_some() {
                    velody_queue::sys::report(format_args!(
                        "usage: velody-queue restore backups/<file>.db"
                    ));
                    velody_queue::sys::exit(2);
                }
                velody_queue::sys::exit(restore::run(arg.as_deref()));
            }
            _ => {}
        }
    }
    let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|err| {
        velody_queue::sys::report(format_args!("runtime cannot start: {err}"));
        velody_queue::sys::exit(2);
    });
    let storage = runtime.block_on(service());
    // Drop outstanding launch and systemctl futures, but never wait for their units.
    runtime.shutdown_timeout(Duration::from_millis(500));
    drop(storage);
}

async fn service() -> db::Storage {
    init_logging();
    let stopping = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(Notify::new());
    let signals = match install_signals(Arc::clone(&stopping), Arc::clone(&shutdown)) {
        Ok(handle) => handle,
        Err(err) => fail(2, "signals cannot be watched", err),
    };
    let config =
        Config::load().unwrap_or_else(|err| fail(err.exit_code(), "configuration rejected", err));
    let settings = Settings::load(&config.data_dir)
        .unwrap_or_else(|err| fail(err.exit_code(), "configuration rejected", err));
    let dir = config.data_dir.display();
    let storage = db::prepare_storage(&config.data_dir)
        .unwrap_or_else(|err| fail(err.exit_code(), format!("storage in {dir}"), err));
    let db_path = storage.db_path.display();
    let database = Arc::new(Mutex::new(
        db::open_database(&storage.db_path, &storage.backups_dir).unwrap_or_else(|err| {
            fail(
                err.exit_code(),
                format!("database {db_path} cannot be opened"),
                err,
            )
        }),
    ));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port))
        .await
        .unwrap_or_else(|err| fail(4, format!("bind 127.0.0.1:{} failed", config.port), err));
    let runner = Runner::new(
        settings,
        &storage,
        Arc::clone(&database),
        Arc::clone(&stopping),
    )
    .unwrap_or_else(|err| fail(2, "the boot id cannot be read", err));
    sched::serve(Arc::clone(&runner));
    let state = AppState {
        key: derive_key(&config.token),
        port: config.port,
        nonces: Arc::new(Mutex::new(NonceCache::new(NONCE_CAPACITY))),
        runner: Arc::clone(&runner),
    };
    tracing::info!("serving 127.0.0.1:{} from {dir}", config.port);
    serve(listener, state, shutdown, PRE_AUTH_WAIT, DRAIN_BOUND).await;
    signals.abort();
    drop(signals.await);
    // 9.6: an open transaction ends first, and none begins after it.
    runner.close();
    storage
}
