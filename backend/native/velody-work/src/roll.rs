//! The controller owns the paths and effects. The same roll runs against fixture trees and a simulated clock in tests.

#[path = "roll/build.rs"]
mod build;
#[path = "roll/checkout.rs"]
mod checkout;
#[path = "roll/plan.rs"]
mod plan;
#[path = "roll/queue.rs"]
mod queue;
#[path = "roll/services.rs"]
mod services;
#[path = "roll/transition.rs"]
mod transition;

use nix::sys::signal::Signal;
use rustix::fs::{FlockOperation, flock};
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_logic::sys;
use velody_store::growth::Repairs;

pub(crate) const USAGE: &str = "Usage: velody-roll --to TAG_OR_COMMIT [--dry] [--wait HOURS]\n       velody-roll --back [--drop-newer] [--wait HOURS]\n\nWait up to 12 hours by default. Even --dry locks, fetches and preflights a detached tree.\n--back returns to the last running version. --drop-newer allows setting newer jobs aside.";

#[derive(Debug)]
enum Direction {
    To { revision: String, dry: bool },
    Back { drop_newer: bool },
}

#[derive(Debug)]
pub(crate) struct Options {
    direction: Direction,
    wait: Duration,
}

impl Options {
    pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        let mut args = args.into_iter();
        let (mut to, mut back, mut dry, mut drop_newer) = (None, false, false, false);
        let mut hours = 12.0_f64;
        while let Some(arg) = args.next() {
            let (flag, value) = arg.split_once('=').map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value)));
            match flag {
                "--to" | "--wait" => {
                    let value = value
                        .map(String::from)
                        .or_else(|| args.next().filter(|v| !v.starts_with("--") && v != "-h"))
                        .ok_or_else(|| format!("{flag} requires a value"))?;
                    if flag == "--to" {
                        to = Some(value);
                    } else {
                        hours = value.parse().map_err(|e| format!("invalid --wait: {e}"))?;
                    }
                }
                _ if value.is_some() => return Err(format!("unrecognized argument: {arg}")),
                "--back" => back = true,
                "--dry" => dry = true,
                "--drop-newer" => drop_newer = true,
                "--help" | "-h" => return Ok(None),
                _ => return Err(format!("unrecognized argument: {arg}")),
            }
        }
        let direction = match (to, back) {
            (Some(_), true) | (None, false) => return Err("choose exactly one of --to and --back".into()),
            (Some(_), false) if drop_newer => return Err("--drop-newer requires --back".into()),
            (None, true) if dry => return Err("--back cannot be combined with --dry".into()),
            (Some(revision), false) => Direction::To { revision, dry },
            (None, true) => Direction::Back { drop_newer },
        };
        let wait = Duration::try_from_secs_f64(hours.max(0.0) * 3600.0).map_err(|e| format!("invalid --wait: {e}"))?;
        Ok(Some(Self { direction, wait }))
    }

    fn dry(&self) -> bool {
        matches!(self.direction, Direction::To { dry: true, .. })
    }

    fn undo(&self) -> bool {
        matches!(self.direction, Direction::Back { .. })
    }

    fn revision(&self) -> &str {
        match &self.direction {
            Direction::To { revision, .. } => revision,
            Direction::Back { .. } => "",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("interrupted by {0}")]
    Interrupted(Signal),
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Command(String),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Manifest(#[from] toml::de::Error),
    #[error(transparent)]
    Pattern(#[from] regex::Error),
}

type Result<T, E = Error> = std::result::Result<T, E>;

fn refuse<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Refused(why.into()))
}

pub(crate) struct Paths {
    live: PathBuf,
    units: PathBuf,
    state: PathBuf,
    queue: PathBuf,
}

impl Paths {
    pub(crate) fn new(home: &Path) -> Self {
        Self {
            live: home.join("yhzion/velody-android"),
            units: home.join(".config/systemd/user"),
            state: home.join(".local/state/velody"),
            queue: home.join(".local/share/velody/queue"),
        }
    }
}

pub(crate) struct Call<'a> {
    pub(crate) argv: Vec<OsString>,
    pub(crate) cwd: &'a Path,
    pub(crate) timeout: Duration,
    pub(crate) build: bool,
    pub(crate) stdin: Option<Vec<u8>>,
}

impl<'a> Call<'a> {
    fn new(cwd: &'a Path, args: &[&str]) -> Self {
        Self { argv: args.iter().map(OsString::from).collect(), cwd, timeout: Duration::from_secs(120), build: false, stdin: None }
    }

    fn arg(mut self, value: impl AsRef<OsStr>) -> Self {
        self.argv.push(value.as_ref().to_owned());
        self
    }
}

#[derive(Default)]
pub(crate) struct Output {
    pub(crate) code: i32,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

impl Output {
    fn text(&self) -> Result<String> {
        String::from_utf8(self.stdout.trim_ascii().to_vec()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e).into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueHealth {
    Ok,
    Degraded,
    Down,
}

pub(crate) trait Runner {
    fn run(&mut self, call: Call<'_>, interruptible: bool) -> Result<Output>;
    fn fetch(&mut self, url: &str) -> Option<Vec<u8>>;
    fn queue_health(&mut self) -> QueueHealth;
    fn now(&self) -> Duration;
    fn wall(&self) -> f64;
    fn sleep(&mut self, duration: Duration, interruptible: bool) -> Result<()>;
    fn check_signal(&mut self) -> Result<()>;
    fn notice(&mut self, message: &str);
}

struct Controller<'a> {
    paths: &'a Paths,
    runner: &'a mut dyn Runner,
    interruptible: bool,
}

impl Controller<'_> {
    fn check(&mut self) -> Result<()> {
        if self.interruptible {
            self.runner.check_signal()?;
        }
        Ok(())
    }

    fn sleep(&mut self, delay: Duration) -> Result<()> {
        self.runner.sleep(delay, self.interruptible)?;
        self.check()
    }

    fn raw(&mut self, call: Call<'_>) -> Result<Output> {
        self.check()?;
        let result = self.runner.run(call, self.interruptible);
        self.check()?;
        result
    }

    fn checked(&mut self, call: Call<'_>) -> Result<Output> {
        let label = call.argv.iter().take(4).map(|v| v.to_string_lossy()).collect::<Vec<_>>().join(" ");
        let output = self.raw(call)?;
        if output.code != 0 {
            let detail = if output.stderr.is_empty() { &output.stdout } else { &output.stderr };
            return Err(Error::Command(format!("{label}: {}", tail(&String::from_utf8_lossy(detail)))));
        }
        Ok(output)
    }

    fn git(&mut self, args: &[&str]) -> Result<String> {
        self.checked(Call::new(&self.paths.live, &["git"]).args(args))?.text()
    }

    fn git_query(&mut self, args: &[&str]) -> Result<String> {
        self.raw(Call::new(&self.paths.live, &["git"]).args(args))?.text()
    }
}

impl Call<'_> {
    fn args(mut self, args: &[&str]) -> Self {
        self.argv.extend(args.iter().map(OsString::from));
        self
    }
}

fn tail(text: &str) -> &str {
    let text = text.trim();
    text.char_indices().rev().nth(399).map_or(text, |(start, _)| text.get(start..).unwrap_or(text))
}

fn hex(text: &str, sizes: &[usize]) -> bool {
    sizes.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Receipt {
    pub(crate) requested: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) services: Vec<services::Service>,
    pub(crate) ok: bool,
    pub(crate) problem: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) running: Option<BTreeMap<services::Service, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) queue: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit: Option<u8>,
}

impl Receipt {
    pub(crate) fn code(&self) -> u8 {
        u8::from(!self.ok)
    }

    pub(crate) fn failure(options: &Options, problem: impl ToString) -> Self {
        Self { to: options.revision().into(), problem: problem.to_string(), ..Self::default() }
    }

    fn write(&self, state: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        sys::replace_file(&state.join("roll.json"), 0o666, &bytes)?;
        if !self.requested.is_empty() {
            sys::replace_file(&state.join("rolls").join(format!("{}.json", self.requested)), 0o666, &bytes)?;
        }
        Ok(())
    }
}

/// How long a roll waits for the proposals while another process has them.
const REPAIRS_WAIT: Duration = Duration::from_secs(5);

fn lock(state: &Path) -> io::Result<Option<File>> {
    fs::create_dir_all(state)?;
    let file = File::create(state.join("roll.lock"))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A busy lock has no JSON result and must not supersede another roll's receipt.
pub(crate) fn report(paths: &Paths, runner: &mut dyn Runner, options: &Options) -> Option<Receipt> {
    let _lock = match lock(&paths.state) {
        Ok(locked) => locked?,
        Err(error) => return Some(Receipt::failure(options, error)),
    };
    let mut ctl = Controller { paths, runner, interruptible: true };
    let mut told = match transition::roll(&mut ctl, options) {
        Ok(told) => told,
        Err(error) => {
            ctl.interruptible = false;
            let mut told = Receipt::failure(options, error);
            if !options.undo()
                && let Ok(requested) =
                    ctl.git_query(&["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{}^{{commit}}", options.revision())])
                && hex(&requested, &[40, 64])
            {
                told.to.clone_from(&requested);
                told.requested = requested;
            }
            told
        }
    };
    if !options.dry() {
        let now = ctl.runner.wall();
        told.at = Some(now);
        told.exit = Some(told.code());
        if told.write(&paths.state).is_err() {
            ctl.runner.notice("could not write the roll's receipt");
        }
        // A roll that somebody stopped, and that has nothing else to tell of, leaves nothing to repair.
        let stopped = matches!(told.problem.as_str(), "interrupted by SIGHUP" | "interrupted by SIGINT" | "interrupted by SIGTERM");
        if !options.undo() && !stopped {
            const ASK: &str = "서버에 새 버전이 제대로 적용됐는지 확인하지 못했어요. 원인을 찾아서 고쳐 볼까요?";
            ctl.interruptible = false;
            let repairs = Repairs::new(paths.state.join("growth.json")).patient_for(REPAIRS_WAIT);
            let kept = if told.ok {
                // A roll that lands takes back what it has made untrue; a name git cannot tell of has not landed.
                repairs.withdraw(ASK, |commit| ctl.contains(&told.to, commit).unwrap_or(false))
            } else {
                // its own receipt, where it has one: the next roll writes over roll.json
                let receipt = if told.requested.is_empty() { "roll.json".to_owned() } else { format!("rolls/{}.json", told.requested) };
                let order = format!(
                    "벨로디 서버를 새 버전으로 바꾸는 deploy/roll.py가 실패했어. 원인을 찾아서 고쳐 줘. 결과는 이 컴퓨터의 {}에 있어.",
                    paths.state.join(receipt).display()
                );
                repairs.propose_about(&format!("roll {}", told.to), ASK, &order, &told.to, now).map(drop)
            };
            if kept.is_err() {
                ctl.runner.notice("could not bring the proposed repairs up to date");
            }
        }
    }
    Some(told)
}
