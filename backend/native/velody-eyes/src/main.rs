//! `velody-eyes WORD`: the programs of the stage and the work that load a trained model on the processor. One program with a
//! word for each, not three programs: they share the loading of the ONNX Runtime, the way they are asked and the way they
//! start ffmpeg, and there is one thing to build and to install.

mod asked;
mod depth;
mod ffmpeg;
mod onnx;
mod palate;
mod senses;

use std::process::ExitCode;
use velody_logic::sys;

fn main() -> ExitCode {
    let mut words = std::env::args_os().skip(1);
    let word = words.next();
    let done = match (word.as_deref().and_then(|word| word.to_str()), words.next()) {
        (Some("palate"), None) => palate::serve(),
        (Some("depth"), None) => depth::serve(),
        (Some("senses"), None) => senses::serve(),
        _ => {
            sys::report(format_args!("usage: velody-eyes palate|depth|senses"));
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            sys::report(format_args!("velody-eyes: {why}"));
            ExitCode::FAILURE
        }
    }
}
