//! What of his a job may look at, and his Rex and his Mac, as `backend/agent_reach.py` looks at them; the web is in `web`.

mod computer;
mod files;

pub use crate::acts::files::realpath;
pub use files::{Screen, py_int};

use crate::run::{self, CollectSpec, Collected, CommandSpec, Decode, EnvSpec, OutError, OutputData, ResolveSpec, StdinSpec};
use serde_json::{Value, json};
use std::{ffi::OsString, fmt, path::PathBuf, time::Duration};
use velody_logic::agent_reach;
use velody_logic::py::{num::json_dumps, raised::Raised, re::Flags, re::Re, text, value};
use velody_logic::sys;

/// Why something of his could not be looked at or told.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The words are for him and the job.
    Refused(String),
    /// What the Python only fell over: the name of its exception.
    Failed(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(words) => f.write_str(words),
            Self::Failed(kind) => f.write_str(kind),
        }
    }
}

impl std::error::Error for Error {}

impl From<Raised> for Error {
    fn from(why: Raised) -> Self {
        match why {
            Raised::Ours("Refused", words) => Self::Refused(words),
            Raised::Python(kind) | Raised::Ours(kind, _) => Self::Failed(kind),
            Raised::Pattern(_) => Self::Failed("error"),
        }
    }
}

/// An `OSError` by the name Python gives it.
fn io(why: std::io::Error) -> Error {
    Error::Failed(crate::acts::files::exception(&why))
}

/// `run(argv, timeout)`: what a program says as text; refused when it fails and says nothing.
async fn told_by(argv: Vec<OsString>, env: EnvSpec, timeout: Duration) -> Result<String, Error> {
    let command = CommandSpec { argv, env, ..CommandSpec::default() };
    let spec = CollectSpec { command, timeout: Some(timeout), decode: Decode::Bytes, ..CollectSpec::default() };
    let done = run::collect(&spec).await.map_err(|why| Error::Failed(child_failed(&why)))?;
    let out = universal(&bytes(done.stdout));
    if !done.exit.ok() && text::strip(&out).is_empty() {
        let why = universal(&bytes(done.stderr));
        let why = text::strip(&why);
        let skipped = text::len_chars(why).saturating_sub(200);
        let last: String = why.chars().skip(skipped).collect();
        return Err(Error::Refused(format!("그건 지금 볼 수 없다: {last}")));
    }
    Ok(out)
}

/// The name `subprocess.run` gives a child that did not run to its end.
pub(crate) fn child_failed(why: &OutError) -> &'static str {
    match why.kind() {
        OutError::NotFound => "FileNotFoundError",
        OutError::NotExecutable => "PermissionError",
        OutError::Timeout { .. } => "TimeoutExpired",
        OutError::Decode => "UnicodeDecodeError",
        OutError::InvalidArg
        | OutError::Cancelled
        | OutError::HelperEnded
        | OutError::HelperError(_)
        | OutError::Spawn(_)
        | OutError::Context { .. } => "OSError",
    }
}

/// `subprocess.run(argv, capture_output=True, timeout=...)`
pub(crate) async fn captured(argv: Vec<OsString>, stdin: StdinSpec, timeout: Duration) -> Result<Collected, OutError> {
    let command = CommandSpec { argv, ..CommandSpec::default() };
    run::collect(&CollectSpec { command, stdin, timeout: Some(timeout), decode: Decode::Bytes, ..CollectSpec::default() }).await
}

/// What a finished child has written, none when it was not captured.
pub(crate) fn bytes(data: Option<OutputData>) -> Vec<u8> {
    match data {
        Some(OutputData::Bytes(bytes) | OutputData::OsBytes(bytes)) => bytes,
        Some(OutputData::Text(text)) => text.into_bytes(),
        None => Vec::new(),
    }
}

/// A program looked for by `names` on the `PATH`, else where it is put by hand.
pub(crate) fn program(env: Option<&str>, name: &str, fallback: PathBuf) -> OsString {
    let spec = ResolveSpec { env_var: env.map(str::to_owned), names: vec![name.to_owned()], ..ResolveSpec::default() };
    run::resolve(&spec).ok().flatten().unwrap_or(fallback).into_os_string()
}

pub struct Reach {
    mac: String,
}

impl Reach {
    /// The Mac by its name in the ssh settings.
    pub fn new(mac: impl Into<String>) -> Self {
        Self { mac: mac.into() }
    }

    pub fn from_env() -> Self {
        Self::new(sys::env_var("VELODY_MAC").unwrap_or_else(|_unset| "mac-ego".to_owned()))
    }

    /// One command of `rex`; what it says.
    pub async fn rex(&self, argv: &[&str]) -> Result<String, Error> {
        let mut line = vec![program(None, "rex", sys::home_dir().join(".local/bin/rex"))];
        line.extend(argv.iter().map(OsString::from));
        told_by(line, EnvSpec::Inherit, Duration::from_secs(15)).await
    }

    /// Every terminal there is now: `{"block", "session_id", "session", "tab", "title", "program"}`.
    pub async fn tabs(&self) -> Result<Vec<Value>, Error> {
        let listed = loaded(&self.rex(&["ls", "--json"]).await?)?;
        let listed = listed.as_object().ok_or(Error::Failed("TypeError"))?;
        let sessions = listed.get("sessions").ok_or(Error::Failed("KeyError"))?.as_array().ok_or(Error::Failed("TypeError"))?;
        let mut out = Vec::new();
        for session in sessions {
            match self.tabs_of(session, &mut out).await {
                Err(Error::Refused(_)) | Ok(()) => {}
                Err(Error::Failed("KeyError" | "JSONDecodeError")) => {}
                Err(other) => return Err(other),
            }
        }
        Ok(out)
    }

    async fn tabs_of(&self, session: &Value, out: &mut Vec<Value>) -> Result<(), Error> {
        let session = session.as_object().ok_or(Error::Failed("TypeError"))?;
        let id = session.get("session_id").ok_or(Error::Failed("KeyError"))?.as_str().ok_or(Error::Failed("TypeError"))?;
        let view = loaded(&self.rex(&["api", "call", "-s", id, "session.view", "{}"]).await?)?;
        let view = view.as_object().ok_or(Error::Failed("AttributeError"))?;
        let windows = match view.get("windows") {
            None => &[][..],
            Some(Value::Array(windows)) => windows,
            // Python goes through the keys or the characters, and none of them names a block
            Some(Value::Object(_) | Value::String(_)) => &[],
            Some(_) => return Err(Error::Failed("TypeError")),
        };
        let block_id = Re::new(r#""block_id":\s*"([^"]+)""#, Flags::EMPTY).map_err(|_why| Error::Failed("error"))?;
        for window in windows {
            let written = json_dumps(window, true, false, false);
            let mut blocks: Vec<&str> = Vec::new();
            for found in block_id.finditer(&written).map_err(|_why| Error::Failed("error"))? {
                if let Some(block) = found.group(1)
                    && !blocks.contains(&block)
                {
                    blocks.push(block);
                }
            }
            for block in blocks {
                let label = |of: &serde_json::Map<String, Value>| {
                    of.get("label").filter(|label| value::truthy(label)).map_or_else(String::new, value::str)
                };
                let tab = window.as_object().ok_or(Error::Failed("AttributeError"))?;
                let mut about = [("title", String::new()), ("program", String::new())];
                for (slot, method) in about.iter_mut().zip(["title", "process"]) {
                    let answer = self.rex(&["block", "call", "-s", id, "-b", block, method, "{}"]).await.and_then(|said| loaded(&said));
                    match answer {
                        Ok(said) if method == "process" => slot.1 = agent_reach::program(&said),
                        Ok(said) => {
                            slot.1 = said.get("title").filter(|title| value::truthy(title)).map_or_else(String::new, value::str);
                        }
                        Err(Error::Refused(_) | Error::Failed("JSONDecodeError")) => {}
                        Err(other) => return Err(other),
                    }
                }
                let [(_, title), (_, running)] = about;
                out.push(json!({"block": block, "session_id": id, "session": label(session), "tab": label(tab), "title": title, "program": running}));
            }
        }
        Ok(())
    }

    /// One command on the Mac, over ssh; how it ended, whatever that was.
    pub async fn mac(&self, command: &str, timeout: Duration, stdin: StdinSpec) -> Result<Collected, Error> {
        let argv = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", &self.mac, command];
        captured(argv.map(OsString::from).into(), stdin, timeout).await.map_err(|why| Error::Failed(child_failed(&why)))
    }
}

/// `text=True`: the three ends of a line are one.
fn universal(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n").replace('\r', "\n")
}

fn loaded(said: &str) -> Result<Value, Error> {
    serde_json::from_str(said).map_err(|_why| Error::Failed("JSONDecodeError"))
}
