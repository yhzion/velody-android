#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;
use velody_queue::auth::{NONCE_CAPACITY, NonceCache, derive_key};
use velody_queue::config::{Config, Settings};
use velody_queue::db::{self, RECOVERY_INTERVAL};
use velody_queue::helpers;
use velody_queue::sched::{self, Runner};
use velody_queue::server::{AppState, DRAIN_BOUND, HEADER_TIMEOUT, serve};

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
    std::process::exit(code)
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"))
        .add_directive("hyper=off".parse().expect("fixed log directive"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .log_internal_errors(false)
        .init();
}

/// Signals are the first act: the first `SIGTERM` or `SIGINT` sets `stopping` and wakes the
/// accept loop; later ones change nothing.
fn install_signals(stopping: Arc<AtomicBool>, shutdown: Arc<Notify>) -> Result<(), std::io::Error> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        stopping.store(true, Ordering::SeqCst);
        shutdown.notify_one();
    });
    Ok(())
}

/// `velody-queue claim|exit-record <folder>` is a helper of a unit (4.2): no runtime, no
/// database, and of the configuration only a test's (`VELODY_QUEUE_TEST_CONFIG`).
fn main() {
    let mut args = std::env::args_os().skip(1);
    if let Some(mode) = args.next()
        && let Some(mode @ ("claim" | "exit-record")) = mode.to_str()
    {
        let Some(folder) = args.next() else {
            eprintln!("usage: velody-queue {mode} <attempt folder>");
            std::process::exit(2);
        };
        std::process::exit(helpers::run(mode, folder.as_ref()));
    }
    service();
}

#[tokio::main]
async fn service() {
    init_logging();
    let stopping = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(Notify::new());
    if let Err(err) = install_signals(Arc::clone(&stopping), Arc::clone(&shutdown)) {
        fail(2, "signals cannot be watched", err);
    }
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
    db::watch_degraded(
        Arc::clone(&database),
        storage.db_path.clone(),
        storage.backups_dir.clone(),
        RECOVERY_INTERVAL,
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port))
        .await
        .unwrap_or_else(|err| fail(4, format!("bind 127.0.0.1:{} failed", config.port), err));
    let has_workers = settings.worker_dir.is_some();
    let runner = Runner::new(settings, Arc::clone(&database), Arc::clone(&stopping))
        .unwrap_or_else(|err| fail(2, "the boot id cannot be read", err));
    // Without a worker backend this instance serves the store, not systemd.
    if has_workers {
        tokio::spawn(sched::run(Arc::clone(&runner)));
    }
    let state = AppState {
        key: derive_key(&config.token),
        port: config.port,
        nonces: Arc::new(Mutex::new(NonceCache::new(NONCE_CAPACITY))),
        stopping,
        db: Arc::clone(&database),
        runner,
    };
    tracing::info!("serving 127.0.0.1:{} from {dir}", config.port);
    serve(listener, state, shutdown, HEADER_TIMEOUT, DRAIN_BOUND).await;
    // 9.6: an open transaction ends first, and none begins after it.
    let _held = database.lock().unwrap_or_else(PoisonError::into_inner);
    std::process::exit(0);
}
