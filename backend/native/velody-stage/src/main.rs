#![forbid(unsafe_code)]
mod access;
mod files;
mod gate;
mod http;
mod locate;
mod ofm;
mod serve;
mod signed;
#[cfg(feature = "test-hooks")]
mod test_hooks;
mod tiles;
mod websocket;

use std::env;
use std::fs;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{Semaphore, TryAcquireError};
use tokio::task::JoinHandle;
use velody_logic::sys;

struct Settings {
    port: u16,
    web: PathBuf,
    data: PathBuf,
    songs: PathBuf,
    podcasts: PathBuf,
    token: PathBuf,
    podcast_key: PathBuf,
    nas: Option<tiles::Mount>,
    trusted: access::Nets,
    files: files::Cache,
}

impl Settings {
    fn load() -> io::Result<Self> {
        let home = env::home_dir().ok_or_else(|| io::Error::other("home unavailable"))?;
        let share = home.join(".local/share/velody");
        let config = home.join(".config/velody");
        let data = env_path("CUE_DATA").unwrap_or_else(|| share.join("stage"));
        let songs = share.join("songs/stage");
        let trusted = access::Nets::load(&config.join("trusted-nets"))?;
        let token = config.join("gateway.token");
        let podcast_key = nonempty_path("VELODY_GATEWAY_TOKEN_FILE").unwrap_or_else(|| token.clone());
        let port = sys::env_var("CUE_PORT")
            .unwrap_or_else(|_| "8122".to_owned())
            .trim()
            .parse()
            .map_err(|_no_number| io::Error::other("invalid CUE_PORT"))?;
        for folder in [data.join("materials"), data.join("tiles"), data.join("recordings"), songs.clone()] {
            fs::create_dir_all(folder)?;
        }
        Ok(Self {
            port,
            data,
            songs,
            token,
            podcast_key,
            trusted,
            podcasts: share.join("podcasts"),
            web: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stage/web"),
            nas: env_path("CUE_TEXTURES").map(|directory| tiles::Mount {
                directory,
                point: env_path("CUE_ASSET_MOUNT").unwrap_or_else(|| PathBuf::from("/mnt/nas-home")),
                source: sys::env_var("CUE_ASSET_SOURCE").unwrap_or_default(),
            }),
            files: files::Cache::load(),
        })
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).map(PathBuf::from)
}
fn nonempty_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Not the request, the configuration entries, or the contents of any secret file.
            sys::report(format_args!("velody-stage: {error}"));
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let settings = Arc::new(Settings::load()?);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).max_blocking_threads(112).enable_all().build()?;
    let result = runtime.block_on(async {
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, settings.port)).await?;
        let port = listener.local_addr()?.port();
        {
            use io::Write;
            writeln!(io::stderr(), "stage on :{port}")?;
        }
        tokio::select! {
            _ = terminate.recv() => Ok(()),
            _ = interrupt.recv() => Ok(()),
            _ = http::serve(listener, settings) => Err(io::Error::other("listener ended")),
        }
    });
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
