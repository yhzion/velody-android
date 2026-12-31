//! `velody-ear ABSOLUTE_NATIVE_DIRECTORY [LOCAL_TRANSCRIPTION_PORT]`. No model path is accepted on stdin.
#![forbid(unsafe_code)]

use std::num::NonZeroU16;
use std::path::PathBuf;
use std::process::ExitCode;
use velody_ears::listener;
use velody_logic::sys;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(directory) = args.next().map(PathBuf::from).filter(|path| path.is_absolute()) else {
        sys::report(format_args!("velody-ear requires an absolute native directory"));
        return ExitCode::FAILURE;
    };
    let port = args.next().unwrap_or_else(|| "8130".into());
    let Some(port) = port.to_str().and_then(|v| v.parse::<NonZeroU16>().ok()).filter(|_| args.next().is_none()) else {
        sys::report(format_args!("expected only a local transcription port after the directory"));
        return ExitCode::FAILURE;
    };
    match listener::serve(&directory, port) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            sys::report(format_args!("velody-ear: {error}"));
            ExitCode::FAILURE
        }
    }
}
