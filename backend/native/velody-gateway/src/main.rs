//! The voice gateway: connect speech, memory and the shared phone actions before accepting any sessions.

use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use std::process::ExitCode;

use tokio::net::TcpListener;
use tokio::task::LocalSet;
use velody_gateway::actions::phones;
use velody_gateway::config::Config;
use velody_gateway::gateway::{Core, Gateway};
use velody_gateway::{access, server};
use velody_logic::sys;
use velody_serve::{Chance, Clock, Ids};

/// `asyncio.to_thread` runs on a pool of `min(32, cpus + 4)` threads.
fn blocking_threads() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from).saturating_add(4).min(32)
}

fn run() -> Result<(), Box<dyn Error>> {
    let config = Config::read()?;
    velody_serve::journal::init(config.debug)?;
    let trusted = access::load(&config)?;
    let token = access::token(&config.token_file)?;
    let clock = Clock::system();
    let runtime =
        tokio::runtime::Builder::new_current_thread().max_blocking_threads(blocking_threads()).enable_io().enable_time().build()?;
    let mut deps = runtime.block_on(server::make_deps(&config));
    phones::install(&mut deps, &config, &clock)?;
    let core = Core::new(config, clock, Ids::Random, Chance::Random, deps)?;
    let port = core.config.port;
    let gateway = Gateway::new(core, token, trusted);
    // All state lives on this thread (`velody_serve`).
    LocalSet::new().block_on(&runtime, async {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).await?;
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
