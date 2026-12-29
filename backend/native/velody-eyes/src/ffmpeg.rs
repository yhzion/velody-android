//! `helper.output`: a program whose words are wanted, run while nobody else may read stdin.

use std::ffi::OsString;
use std::time::Duration;
use velody_logic::py::text::repr_str;
use velody_out::run::{CollectSpec, CommandSpec, OutError, OutputData, StderrSpec, collect};

const PATIENCE: Duration = Duration::from_secs(300);

/// What a program writes. It gets no stdin: ffmpeg reads whatever is there, and that would be the next request. The words
/// of a failure are those of `subprocess`.
pub(crate) fn output(runtime: &tokio::runtime::Runtime, argv: &[String]) -> Result<Vec<u8>, String> {
    let spec = CollectSpec {
        command: CommandSpec { argv: argv.iter().map(OsString::from).collect(), program_label: Some("ffmpeg"), ..CommandSpec::default() },
        stderr: StderrSpec::Null,
        timeout: Some(PATIENCE),
        ..CollectSpec::default()
    };
    let named = || format!("Command '[{}]'", argv.iter().map(|one| repr_str(one)).collect::<Vec<_>>().join(", "));
    let ran = runtime.block_on(collect(&spec)).map_err(|why| match why.kind() {
        OutError::Timeout { .. } => format!("{} timed out after {} seconds", named(), PATIENCE.as_secs()),
        OutError::InvalidArg
        | OutError::NotFound
        | OutError::NotExecutable
        | OutError::Cancelled
        | OutError::Decode
        | OutError::HelperEnded
        | OutError::HelperError(_)
        | OutError::Spawn(_)
        | OutError::Context { .. } => format!("{}: {why}", named()),
    })?;
    if !ran.exit.ok() {
        return Err(format!("{} returned non-zero exit status {}.", named(), ran.exit.python_rc()));
    }
    match ran.stdout {
        Some(OutputData::Bytes(bytes)) => Ok(bytes),
        Some(OutputData::Text(_) | OutputData::OsBytes(_)) | None => Ok(Vec::new()),
    }
}

pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|why| why.to_string())
}
