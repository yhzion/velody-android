//! `subprocess.run(argv, capture_output=True, text=True, timeout=…)` as the callers of git, GitHub and Rex read it: how
//! the program ended, and what Python raises when it did not.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use velody_logic::py::{os, text as words};

use super::{CollectSpec, CommandSpec, EnvSpec, OutError, OutputData, StdinSpec, collect};

/// One start. `argv` begins with the program's name, looked up on `PATH`.
pub struct TextRun<'a> {
    pub argv: &'a [&'a str],
    pub cwd: Option<&'a Path>,
    /// Set over the environment of the service.
    pub env: &'a [(&'a str, &'a str)],
    /// `input=`; without it stdin is `DEVNULL`.
    pub input: Option<Vec<u8>>,
    pub timeout_s: u64,
    /// What the log calls the program.
    pub label: &'static str,
}

/// A program that ended. A signal is its negative number, as `returncode`.
#[derive(Debug, Default)]
pub struct Ran {
    pub code: i64,
    pub out: String,
    pub err: String,
}

/// Why there is no answer, in the words of the Python's exception.
#[derive(Debug)]
pub enum NotRun {
    /// `subprocess.TimeoutExpired`: it was killed.
    Timeout(String),
    /// `OSError`: it was not started.
    Os(String),
    /// `UnicodeDecodeError`: what it wrote is no text. No caller of the Python catches it with the two above.
    NotText(String),
}

impl NotRun {
    #[must_use]
    pub fn words(&self) -> &str {
        match self {
            Self::Timeout(words) | Self::Os(words) | Self::NotText(words) => words,
        }
    }
}

impl std::fmt::Display for NotRun {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.words())
    }
}

impl std::error::Error for NotRun {}

fn argv_repr(argv: &[&str]) -> String {
    format!("[{}]", argv.iter().map(|one| words::repr_str(one)).collect::<Vec<_>>().join(", "))
}

fn refused(run: &TextRun<'_>, error: &OutError) -> NotRun {
    let program = Path::new(run.argv.first().copied().unwrap_or_default());
    let not_there = |number: i32| std::io::Error::from_raw_os_error(number);
    match error.kind() {
        OutError::Timeout { .. } => NotRun::Timeout(format!("Command '{}' timed out after {} seconds", argv_repr(run.argv), run.timeout_s)),
        // The child fails in its `chdir` before it looks for the program.
        OutError::NotFound => match run.cwd.filter(|cwd| !cwd.is_dir()) {
            Some(cwd) => NotRun::Os(os::error(&not_there(if cwd.exists() { 20 } else { 2 }), cwd)),
            None => NotRun::Os(os::error(&not_there(2), program)),
        },
        OutError::NotExecutable => NotRun::Os(os::error(&not_there(13), program)),
        OutError::Spawn(wrong) => NotRun::Os(os::error(wrong, program)),
        OutError::InvalidArg => NotRun::Os("embedded null byte".to_owned()),
        OutError::Cancelled | OutError::Decode | OutError::HelperEnded | OutError::HelperError(_) | OutError::Context { .. } => {
            NotRun::Os(error.to_string())
        }
    }
}

fn decoded(data: Option<OutputData>) -> Result<String, NotRun> {
    let Some(OutputData::Bytes(bytes)) = data else { return Ok(String::new()) };
    match String::from_utf8(bytes) {
        Ok(said) => Ok(os::newlines(said)),
        Err(wrong) => Err(NotRun::NotText(os::not_utf8(wrong.as_bytes()))),
    }
}

/// Runs it to its end. Nothing here hears a cancel: the Python runs these in a thread of its own.
///
/// # Errors
/// See [`NotRun`].
pub async fn text(mut run: TextRun<'_>) -> Result<Ran, NotRun> {
    let env = if run.env.is_empty() {
        EnvSpec::Inherit
    } else {
        let set: BTreeMap<OsString, OsString> = run.env.iter().map(|&(key, value)| (key.into(), value.into())).collect();
        EnvSpec::Overlay { set, unset: Vec::new() }
    };
    let spec = CollectSpec {
        command: CommandSpec {
            argv: run.argv.iter().map(OsString::from).collect(),
            env,
            cwd: run.cwd.map(Path::to_path_buf),
            nice: None,
            program_label: Some(run.label),
        },
        stdin: run.input.take().map_or(StdinSpec::Null, StdinSpec::Bytes),
        timeout: Some(Duration::from_secs(run.timeout_s)),
        ..CollectSpec::default()
    };
    let done = collect(&spec).await.map_err(|error| refused(&run, &error))?;
    Ok(Ran { code: i64::from(done.exit.python_rc()), out: decoded(done.stdout)?, err: decoded(done.stderr)? })
}
