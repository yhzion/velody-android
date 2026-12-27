//! The bridge the phone reads: dependency health and cached music. `velody-bridge HOST PORT`, else `VELODY_HOST` and `VELODY_PORT`.
#![forbid(unsafe_code)]
mod health;
mod http;
mod media;

use std::{process::ExitCode, sync::Arc};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let setting = |n: usize, name: &str, default: &str| {
        args.get(n).cloned().or_else(|| std::env::var(name).ok()).unwrap_or_else(|| default.to_owned())
    };
    let Ok(port) = setting(1, "VELODY_PORT", "8120").parse::<u16>() else { return tell("VELODY_PORT is no port") };
    let host = setting(0, "VELODY_HOST", "0.0.0.0");
    let Ok(listener) = TcpListener::bind((host.as_str(), port)).await else { return tell(&format!("{host}:{port} cannot be bound")) };
    println!("velody bridge listening on http://{host}:{port}");
    let server = tokio::spawn(http::serve(listener, Arc::new(health::Config::from_env())));
    // As today: Ctrl-C ends the service where it stands. SIGTERM needs no handler: its default does the same, at once.
    if let Ok(mut stop) = signal(SignalKind::interrupt()) {
        stop.recv().await;
    }
    server.abort();
    ExitCode::SUCCESS
}

fn tell(what: &str) -> ExitCode {
    eprintln!("velody-bridge: {what}");
    ExitCode::from(1)
}
