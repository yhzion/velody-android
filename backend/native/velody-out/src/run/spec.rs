use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::os::unix::{ffi::OsStrExt, process::ExitStatusExt};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl From<std::process::ExitStatus> for Exit {
    fn from(status: std::process::ExitStatus) -> Self {
        Self { code: status.code(), signal: status.signal() }
    }
}

impl Exit {
    pub fn python_rc(self) -> i32 {
        self.code.or_else(|| self.signal.map(i32::saturating_neg)).unwrap_or(1)
    }

    pub fn ok(self) -> bool {
        self.code == Some(0)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Decode {
    #[default]
    Bytes,
    Utf8Strict,
    Utf8Lossy,
    OsBytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputData {
    Bytes(Vec<u8>),
    Text(String),
    OsBytes(Vec<u8>),
}

impl Decode {
    pub(crate) fn output(self, bytes: Vec<u8>) -> Result<OutputData, OutError> {
        match self {
            Self::Bytes => Ok(OutputData::Bytes(bytes)),
            Self::OsBytes => Ok(OutputData::OsBytes(bytes)),
            Self::Utf8Strict => String::from_utf8(bytes).map(OutputData::Text).map_err(|_place| OutError::Decode),
            Self::Utf8Lossy => Ok(OutputData::Text(match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(invalid) => String::from_utf8_lossy(invalid.as_bytes()).into_owned(),
            })),
        }
    }
}

#[derive(Default, Clone)]
pub enum EnvSpec {
    #[default]
    Inherit,
    Overlay {
        set: BTreeMap<OsString, OsString>,
        unset: Vec<OsString>,
    },
    ClearWith(BTreeMap<OsString, OsString>),
}

impl EnvSpec {
    pub(crate) fn build(&self) -> Result<BTreeMap<OsString, OsString>, OutError> {
        let (mut env, set) = match self {
            Self::Inherit => return Ok(std::env::vars_os().collect()),
            Self::Overlay { set, unset } => {
                let mut env: BTreeMap<_, _> = std::env::vars_os().collect();
                for key in unset {
                    validate_key(key)?;
                    env.remove(key);
                }
                (env, set)
            }
            Self::ClearWith(set) => (BTreeMap::new(), set),
        };
        for (key, value) in set {
            validate_key(key)?;
            validate_os(value)?;
            env.insert(key.clone(), value.clone());
        }
        Ok(env)
    }
}

pub(crate) fn validate_key(key: &OsStr) -> Result<(), OutError> {
    validate_os(key)?;
    if key.is_empty() || key.as_bytes().contains(&b'=') {
        return Err(OutError::InvalidArg);
    }
    Ok(())
}

pub(crate) fn validate_os(value: &OsStr) -> Result<(), OutError> {
    if value.as_bytes().contains(&0) { Err(OutError::InvalidArg) } else { Ok(()) }
}

pub(crate) fn validate_argv(argv: &[OsString]) -> Result<(), OutError> {
    if argv.is_empty() {
        return Err(OutError::InvalidArg);
    }
    argv.iter().try_for_each(|a| validate_os(a))
}

#[derive(Default, Clone)]
pub struct CommandSpec {
    pub argv: Vec<OsString>,
    pub env: EnvSpec,
    pub cwd: Option<PathBuf>,
    pub nice: Option<i32>,
    /// Optional trusted diagnostic label, never derived from request data or `argv`.
    pub program_label: Option<&'static str>,
}

#[derive(Default, Clone)]
pub enum StdinSpec {
    #[default]
    Null,
    Bytes(Vec<u8>),
    File(PathBuf),
}

#[derive(Default, Clone)]
pub enum StdoutSpec {
    #[default]
    Capture,
    Null,
    File(PathBuf),
}

#[derive(Default, Clone)]
pub enum StderrSpec {
    #[default]
    Capture,
    /// Where this program's own goes.
    Inherit,
    Null,
    Merge,
    FileAppend(PathBuf),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StopPolicy {
    #[default]
    Kill,
    TermThenKill {
        grace: Duration,
    },
}

#[derive(Default, Clone)]
pub struct CollectSpec {
    pub command: CommandSpec,
    pub stdin: StdinSpec,
    pub stdout: StdoutSpec,
    pub stderr: StderrSpec,
    pub decode: Decode,
    pub timeout: Option<Duration>,
    pub max_bytes: Option<usize>,
}

pub struct Collected {
    pub exit: Exit,
    pub stdout: Option<OutputData>,
    pub stderr: Option<OutputData>,
    pub truncated: bool,
}

pub enum OutError {
    InvalidArg,
    NotFound,
    NotExecutable,
    Timeout { stdout: Vec<u8>, stderr: Vec<u8> },
    Cancelled,
    Decode,
    HelperEnded,
    HelperError(String),
    Spawn(io::Error),
    Context { shape: &'static str, program: &'static str, error: Box<OutError> },
}

impl OutError {
    pub fn kind(&self) -> &Self {
        match self {
            Self::Context { error, .. } => error.kind(),
            Self::InvalidArg
            | Self::NotFound
            | Self::NotExecutable
            | Self::Timeout { .. }
            | Self::Cancelled
            | Self::Decode
            | Self::HelperEnded
            | Self::HelperError(_)
            | Self::Spawn(_) => self,
        }
    }

    pub fn name(&self) -> &'static str {
        match self.kind() {
            Self::InvalidArg => "InvalidArg",
            Self::NotFound => "NotFound",
            Self::NotExecutable => "NotExecutable",
            Self::Timeout { .. } => "Timeout",
            Self::Cancelled => "Cancelled",
            Self::Decode => "Decode",
            Self::HelperEnded => "HelperEnded",
            Self::HelperError(_) => "HelperError",
            Self::Spawn(_) => "Spawn",
            Self::Context { .. } => "Context",
        }
    }

    pub(crate) fn timeout() -> Self {
        Self::Timeout { stdout: Vec::new(), stderr: Vec::new() }
    }
}

impl fmt::Display for OutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Context { shape, program, error } => write!(f, "{shape} ({program}): {error}"),
            Self::Spawn(error) => match error.raw_os_error() {
                Some(errno) => write!(f, "Spawn (errno {errno})"),
                None => write!(f, "Spawn ({:?})", error.kind()),
            },
            Self::InvalidArg
            | Self::NotFound
            | Self::NotExecutable
            | Self::Timeout { .. }
            | Self::Cancelled
            | Self::Decode
            | Self::HelperEnded
            | Self::HelperError(_) => f.write_str(self.name()),
        }
    }
}

impl fmt::Debug for OutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for OutError {}

#[derive(Clone, Copy)]
pub(crate) struct Actor {
    pub shape: &'static str,
    pub program: &'static str,
}

impl Actor {
    pub(crate) fn new(shape: &'static str, command: &CommandSpec) -> Self {
        Self { shape, program: command.program_label.unwrap_or("child program") }
    }

    pub(crate) fn error(self, error: OutError) -> OutError {
        if matches!(error, OutError::Context { .. }) {
            error
        } else {
            OutError::Context { shape: self.shape, program: self.program, error: Box::new(error) }
        }
    }

    pub(crate) fn log(self, error: OutError) {
        tracing::warn!("{}", self.error(error));
    }
}
