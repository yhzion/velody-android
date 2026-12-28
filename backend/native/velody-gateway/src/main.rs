//! The voice gateway: phone <-> ears and hands, as `backend/voice_gateway.py` `main`. The Python one is installed; this
//! program is the frame of its port and is wired into no unit.

use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use std::process::ExitCode;

use tokio::net::TcpListener;
use tokio::task::LocalSet;
use velody_gateway::config::Config;
use velody_gateway::deps::Deps;
use velody_gateway::gateway::{Core, Gateway};
use velody_gateway::{access, log, server};
use velody_logic::sys;
use velody_serve::{Chance, Clock, Ids};

/// `asyncio.to_thread` runs on a pool of `min(32, cpus + 4)` threads.
fn blocking_threads() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from).saturating_add(4).min(32)
}

fn run() -> Result<(), Box<dyn Error>> {
    let config = Config::read()?;
    log::init(config.debug)?;
    let trusted = access::load(&config)?;
    let token = access::token(&config.token_file)?;
    // nothing of what the gateway asks of others is built yet, as if every one of them were `None`
    let core = Core::new(config, Clock::system(), Ids::Random, Chance::Random, Deps::default())?;
    let port = core.config.port;
    let gateway = Gateway::new(core, token, trusted);
    let runtime =
        tokio::runtime::Builder::new_current_thread().max_blocking_threads(blocking_threads()).enable_io().enable_time().build()?;
    // All state lives on this thread (`velody_serve`).
    LocalSet::new().block_on(&runtime, async {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).await?;
        tracing::warn!(target: log::GATEWAY, "a frame of the gateway: it greets a phone and answers ping; what else is asked of it may end it, as not yet ported");
        server::serve(gateway, listener).await;
        Ok::<(), std::io::Error>(())
    })?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            sys::report(format_args!("velody-gateway: {error}"));
            ExitCode::FAILURE
        }
    }
}
