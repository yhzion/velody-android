//! `velody-eyes WORD`: the programs of the stage and the work that load a trained model on the processor. One program with a
//! word for each, not three programs: they share the loading of the ONNX Runtime, the way they are asked and the way they
//! start ffmpeg, and there is one thing to build and to install.

mod asked;
mod depth;
mod ffmpeg;
mod local;
mod onnx;
mod palate;
mod road;
mod senses;
mod vectors;
mod voices;
mod watch;

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use velody_logic::sys;

fn main() -> ExitCode {
    let mut words = std::env::args_os().skip(1);
    let (word, more) = (words.next(), words.next());
    let known = |word: &Option<OsString>| word.as_deref().map(|word| word.to_str().unwrap_or("?").to_owned());
    let last = words.next();
    let done = match (known(&word).as_deref(), known(&more).as_deref()) {
        (Some("voices"), Some(_)) if let (Some(out), Some(parts)) = (&more, &last) => voices::speak(Path::new(out), Path::new(parts)),
        (Some("palate"), None) => palate::serve(),
        (Some("depth"), None) => depth::serve(),
        (Some("road"), None) => road::serve(),
        (Some("senses"), None) => senses::serve(),
        (Some("vectors"), None) => vectors::serve(),
        (Some("watch"), None) => watch::serve(),
        (Some("watch"), Some("--install")) => watch::install(),
        _ => {
            sys::report(format_args!("usage: velody-eyes palate|depth|road|senses|vectors|watch, or voices OUT PARTS"));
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
