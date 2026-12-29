//! `velody-stt [HOST [PORT]]`, else `VELODY_VOICE_HOST` and `VELODY_VOICE_PORT`.
#![forbid(unsafe_code)]

use std::process::ExitCode;

use velody_ears::service::{self, Settings};
use velody_logic::sys;

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|panic| sys::report(format_args!("velody-stt: {panic}"))));
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            sys::report(format_args!("velody-stt: {error}"));
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let host = args.next().or_else(|| sys::env_var("VELODY_VOICE_HOST").ok()).unwrap_or_else(|| "127.0.0.1".to_owned());
    let port = args.next().or_else(|| sys::env_var("VELODY_VOICE_PORT").ok()).unwrap_or_else(|| "8130".to_owned());
    let port: u16 = port.parse().map_err(|error| format!("port {port:?}: {error}"))?;
    let (mut recognizer, runtime) = service::load(&Settings::read()?)?;
    let loop_thread = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|error| error.to_string())?;
    loop_thread.block_on(async {
        let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).map_err(|error| error.to_string())?;
        // Ctrl-C ends the service where it stands; SIGTERM keeps its default action.
        let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await.map_err(|error| error.to_string())?;
        service::say(format_args!("velody voice service listening on http://{host}:{port}"));
        tokio::select! {
            ended = service::serve(move |samples, words| recognizer.transcribe(samples, words), runtime, listener) => {
                ended.map_err(|error| error.to_string())
            }
            _ = stop.recv() => Ok(()),
        }
    })
}
