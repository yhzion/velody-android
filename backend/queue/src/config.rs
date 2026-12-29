use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use crate::helpers;

pub const DEFAULT_PORT: u16 = 8123;
/// The beginning of the unit names of the live queue (9.1).
pub const DEFAULT_UNIT_PREFIX: &str = "velody-q";
/// The longest prefix; with job id and number a unit name stays below systemd's 255.
const MAX_PREFIX: usize = 100;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("no home directory for the default paths")]
    NoHome,
    #[error("bad port value {0:?}")]
    BadPort(String),
    #[error("token file {path} cannot be read: {source}")]
    TokenUnavailable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("token file {path} is empty")]
    EmptyToken { path: PathBuf },
    #[error("bad unit prefix {0:?}")]
    BadPrefix(String),
    #[error("XDG_RUNTIME_DIR is not set: there is no runtime folder")]
    NoRuntime,
    #[error("test configuration {0} cannot be read")]
    TestConfig(String),
    #[error("a test configuration needs VELODY_QUEUE_HOME and a unit prefix of its own")]
    TestGuard,
    #[error("path {0:?} cannot stand in a unit property")]
    BadPath(PathBuf),
    #[error("VELODY_QUEUE_HOME and a unit prefix of one's own come together or not at all")]
    HalfOwn,
    #[error("the socket path {0:?} is 108 bytes or more")]
    SocketTooLong(PathBuf),
    #[error("the running program cannot be located: {0}")]
    NoProgram(#[source] std::io::Error),
}

impl ConfigError {
    pub fn exit_code(&self) -> i32 {
        2
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub port: u16,
    pub token: Vec<u8>,
}

fn parse_port(value: &str) -> Result<u16, ConfigError> {
    match value.parse::<u16>() {
        Ok(port) if port != 0 => Ok(port),
        _ => Err(ConfigError::BadPort(value.to_owned())),
    }
}

fn home_dir() -> Result<PathBuf, ConfigError> {
    env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or(ConfigError::NoHome)
}

fn path_from_env(var: &str, default: impl Fn(&Path) -> PathBuf) -> Result<PathBuf, ConfigError> {
    if let Some(value) = env::var_os(var).filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(value));
    }
    Ok(default(&home_dir()?))
}

impl Config {
    pub fn load() -> Result<Self, ConfigError> {
        let data_dir = path_from_env("VELODY_QUEUE_HOME", |home| {
            home.join(".local/share/velody/queue")
        })?;
        let token_file = path_from_env("VELODY_GATEWAY_TOKEN_FILE", |home| {
            home.join(".config/velody/gateway.token")
        })?;
        let port = match crate::sys::env_var("VELODY_QUEUE_PORT") {
            Ok(value) => parse_port(&value)?,
            Err(env::VarError::NotPresent) => DEFAULT_PORT,
            Err(env::VarError::NotUnicode(_)) => Err(ConfigError::BadPort("not UTF-8".into()))?,
        };
        let token = fs::read(&token_file)
            .map_err(|source| ConfigError::TokenUnavailable {
                path: token_file.clone(),
                source,
            })?
            .trim_ascii()
            .to_vec();
        if token.is_empty() {
            return Err(ConfigError::EmptyToken { path: token_file });
        }
        Ok(Self {
            data_dir,
            port,
            token,
        })
    }
}

fn set_var(name: &str) -> Option<std::ffi::OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

/// The beginning of every unit name of this queue: `a-z`, `0-9` and `-`, never the agent's
/// `velody-job`, and only the live queue's begins with `velody-q` (9.1). A leading `-`
/// would read as an option of `systemctl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitPrefix(String);

impl UnitPrefix {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        let fits = (1..=MAX_PREFIX).contains(&text.len()) && text.bytes().all(plain);
        let as_live = text.starts_with(DEFAULT_UNIT_PREFIX) && text != DEFAULT_UNIT_PREFIX;
        if !fits || as_live || text.starts_with('-') || text.starts_with("velody-job") {
            return Err(ConfigError::BadPrefix(text.to_owned()));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        match set_var("VELODY_QUEUE_UNIT_PREFIX") {
            None => Self::parse(DEFAULT_UNIT_PREFIX),
            Some(value) => Self::parse(&value.to_string_lossy()),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 9.1: a home of one's own and a prefix of one's own come together or not at all.
    pub fn check_own_home(&self, own_home: bool) -> Result<(), ConfigError> {
        if own_home == (self.as_str() == DEFAULT_UNIT_PREFIX) {
            return Err(ConfigError::HalfOwn);
        }
        Ok(())
    }
}

/// The times of 6.1 the runner keeps; a test configuration shortens them.
#[derive(Debug, Clone)]
pub struct Times {
    pub settle_every: Duration,
    pub launch_limit: Duration,
    /// Seconds, as the stored times are.
    pub stop_escalate: u64,
    pub runtime_max: u64,
    pub timeout_stop: u64,
    /// How often the units are listed for strays besides before a start (4.4).
    pub stray_every: Duration,
    /// How long a degraded service waits before it tries to write again (4.6).
    pub disk_recheck: Duration,
    /// How often the sweep and prune run (9.4).
    pub sweep_every: Duration,
    /// How often the daily copy is checked (10).
    pub backup_check: Duration,
}

/// What makes a helper of a unit fail on purpose (tests only).
#[derive(Debug, Default, Deserialize)]
pub struct HelperFaults {
    pub claim: Option<String>,
    pub exit_record: Option<String>,
    pub exit_record_delay: Option<f64>,
    pub prepare: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct TestTimes {
    settle_every: Option<f64>,
    launch_limit: Option<f64>,
    stop_escalate: Option<f64>,
    runtime_max: Option<u64>,
    timeout_stop: Option<u64>,
    stray_every: Option<f64>,
    disk_recheck: Option<f64>,
    sweep_every: Option<f64>,
    backup_check: Option<f64>,
}

/// The file `VELODY_QUEUE_TEST_CONFIG` names.
#[derive(Debug, Default, Deserialize)]
pub struct TestConfig {
    #[serde(skip)]
    path: PathBuf,
    worker_dir: Option<PathBuf>,
    python: Option<PathBuf>,
    memory_max: Option<String>,
    #[serde(default)]
    times: TestTimes,
    #[serde(default)]
    pub helper_faults: HelperFaults,
}

impl TestConfig {
    /// The test configuration, if one is named; refused without a home and a unit prefix of
    /// the test's own, so that no test setting ever reaches the live queue.
    pub fn from_env() -> Result<Option<Self>, ConfigError> {
        let Some(path) = set_var("VELODY_QUEUE_TEST_CONFIG").map(PathBuf::from) else {
            return Ok(None);
        };
        let own = set_var("VELODY_QUEUE_UNIT_PREFIX").is_some()
            && UnitPrefix::from_env()?.as_str() != DEFAULT_UNIT_PREFIX;
        if !own || set_var("VELODY_QUEUE_HOME").is_none() {
            return Err(ConfigError::TestGuard);
        }
        let unread = || ConfigError::TestConfig(path.display().to_string());
        let text = fs::read(&path).map_err(|error| {
            tracing::warn!(
                "test configuration {} cannot be read: {error}",
                path.display()
            );
            unread()
        })?;
        let mut config: Self = serde_json::from_slice(&text).map_err(|error| {
            tracing::warn!(
                "test configuration {} cannot be read: {error}",
                path.display()
            );
            unread()
        })?;
        config.path = path;
        Ok(Some(config))
    }
}

#[derive(Debug)]
pub enum Workers {
    Installed(PathBuf),
    Fixtures { dir: PathBuf, python: PathBuf },
}

/// What the scheduler runs units with.
#[derive(Debug)]
pub struct Settings {
    /// The data folder, with `work/` in it.
    pub home: PathBuf,
    /// The queue's folder on tmpfs (8.1).
    pub runtime: PathBuf,
    pub xdg_runtime: PathBuf,
    pub prefix: UnitPrefix,
    pub workers: Option<Workers>,
    pub memory_max: String,
    pub episodes: PathBuf,
    /// `velody-queue` beside the running program: the helpers of every unit (9.1).
    pub helper: PathBuf,
    pub times: Times,
    /// The preparation of an attempt meets a full disk (tests only, 4.6).
    pub prepare_full: bool,
    pub test_config: Option<PathBuf>,
}

/// systemd splits and expands the command lines of a unit; a path that it would change is
/// refused instead of quoted.
fn unit_safe(path: &Path) -> Result<(), ConfigError> {
    let changed = |c: char| c.is_whitespace() || "\"'\\%$;".contains(c);
    match path.to_str() {
        Some(text) if path.is_absolute() && !text.contains(changed) => Ok(()),
        _ => Err(ConfigError::BadPath(path.to_owned())),
    }
}

fn seconds(value: Option<f64>, default: u64) -> Duration {
    value
        .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
        .unwrap_or(Duration::from_secs(default))
}

/// The room of `sun_path`, its ending NUL included.
const SUN_PATH: usize = 108;

/// The queue's folder on tmpfs. 9.1: a home of one's own and a prefix of one's own come
/// together or not at all; 4.6: the socket in the folder can be bound.
fn runtime_folder(
    xdg_runtime: &Path,
    own_home: bool,
    prefix: &UnitPrefix,
) -> Result<PathBuf, ConfigError> {
    prefix.check_own_home(own_home)?;
    let folder = if own_home {
        xdg_runtime.join(format!("velody-queue-test-{}", prefix.as_str()))
    } else {
        xdg_runtime.join("velody-queue")
    };
    let socket = folder.join(helpers::SOCKET);
    if socket.as_os_str().len() >= SUN_PATH {
        return Err(ConfigError::SocketTooLong(socket));
    }
    Ok(folder)
}

impl Settings {
    /// `home` is the data folder the binary opened.
    pub fn load(home: &Path) -> Result<Self, ConfigError> {
        let test = TestConfig::from_env()?.unwrap_or_default();
        let test_config = Some(test.path).filter(|path| !path.as_os_str().is_empty());
        let prefix = UnitPrefix::from_env()?;
        let xdg_runtime = set_var("XDG_RUNTIME_DIR").map(PathBuf::from);
        let xdg_runtime = xdg_runtime.ok_or(ConfigError::NoRuntime)?;
        let own_home = set_var("VELODY_QUEUE_HOME").is_some();
        let runtime = runtime_folder(&xdg_runtime, own_home, &prefix)?;
        let episodes = if own_home {
            home.join("podcasts")
        } else {
            home_dir()?.join(".local/share/velody/podcasts")
        };
        let beside = env::current_exe().map_err(ConfigError::NoProgram)?;
        let helper = beside.with_file_name("velody-queue");
        let fixtures = test.worker_dir.or_else(|| {
            own_home
                .then(|| set_var("VELODY_QUEUE_WORKER_DIR").map(PathBuf::from))
                .flatten()
        });
        let workers = match fixtures {
            Some(dir) => {
                unit_safe(&dir)?;
                Some(Workers::Fixtures {
                    dir,
                    python: test.python.unwrap_or_else(|| "python3".into()),
                })
            }
            None => match set_var("VELODY_QUEUE_LAUNCHER").map(PathBuf::from) {
                Some(path) => {
                    unit_safe(&path)?;
                    Some(Workers::Installed(path))
                }
                None => None,
            },
        };
        unit_safe(home)?;
        unit_safe(&helper)?;
        let times = test.times;
        Ok(Self {
            home: home.to_owned(),
            runtime,
            xdg_runtime,
            prefix,
            prepare_full: test.helper_faults.prepare.as_deref() == Some("enospc"),
            workers,
            memory_max: test.memory_max.unwrap_or_else(|| "12G".into()),
            episodes,
            helper,
            times: Times {
                settle_every: seconds(times.settle_every, 5),
                launch_limit: seconds(times.launch_limit, 20),
                stop_escalate: times.stop_escalate.map_or(30, |secs| {
                    Duration::try_from_secs_f64(secs.ceil()).map_or(30, |d| d.as_secs())
                }),
                runtime_max: times.runtime_max.unwrap_or(1_800),
                timeout_stop: times.timeout_stop.unwrap_or(10),
                stray_every: seconds(times.stray_every, 300),
                disk_recheck: seconds(times.disk_recheck, 60),
                sweep_every: seconds(times.sweep_every, 300),
                backup_check: seconds(times.backup_check, 3_600),
            },
            test_config,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_rejects_empty_zero_and_overflow() {
        assert!(parse_port("").is_err());
        assert!(parse_port("0").is_err());
        assert!(parse_port("65536").is_err());
        assert!(parse_port("abc").is_err());
        assert!(matches!(parse_port("8123"), Ok(8123)));
    }

    #[test]
    fn a_prefix_never_reaches_the_agents_units_or_a_pattern() {
        for bad in [
            "",
            "velody-job",
            "velody-job-1",
            "a*",
            "a/b",
            "A",
            "-q",
            "a b",
        ] {
            assert!(UnitPrefix::parse(bad).is_err(), "{bad}");
        }
        assert!(UnitPrefix::parse("vqt-r01-0a1b2c").is_ok());
        // Only the live queue's own begins as it does.
        assert!(UnitPrefix::parse(DEFAULT_UNIT_PREFIX).is_ok());
        assert!(UnitPrefix::parse("velody-q-test").is_err());
        assert!(UnitPrefix::parse("velody-qx").is_err());
    }

    #[test]
    fn a_home_and_a_prefix_of_ones_own_come_together_and_the_socket_fits() {
        let xdg = Path::new("/run/user/1000");
        let live = UnitPrefix::parse(DEFAULT_UNIT_PREFIX).unwrap();
        let own = UnitPrefix::parse("vqt-a").unwrap();
        assert!(runtime_folder(xdg, false, &live).is_ok());
        assert!(runtime_folder(xdg, true, &own).is_ok());
        for (own_home, prefix) in [(true, &live), (false, &own)] {
            let refused = runtime_folder(xdg, own_home, prefix);
            assert!(matches!(refused, Err(ConfigError::HalfOwn)));
        }
        // `<xdg>/velody-queue/disk-full.sock` is 28 bytes longer than `<xdg>`.
        let long = |bytes: usize| PathBuf::from(format!("/{}", "x".repeat(bytes - 29)));
        assert!(runtime_folder(&long(107), false, &live).is_ok());
        let long_prefix = UnitPrefix::parse(&"a".repeat(60)).unwrap();
        for refused in [
            runtime_folder(xdg, true, &long_prefix),
            runtime_folder(&long(108), false, &live),
        ] {
            assert!(matches!(refused, Err(ConfigError::SocketTooLong(_))));
        }
    }

    #[test]
    fn a_path_a_unit_would_change_is_refused() {
        assert!(unit_safe(Path::new("/var/lib/velody-queue_1.2")).is_ok());
        assert!(unit_safe(Path::new("relative/path")).is_err());
        for changed in [" ", "\t", "\"", "'", "\\", "%", "$", ";"] {
            let path = format!("/srv/a{changed}b");
            assert!(unit_safe(Path::new(&path)).is_err(), "{changed:?}");
        }
    }

    #[test]
    fn a_default_path_lies_under_the_home_of_the_user() {
        // Read, never set: the tests share the environment.
        let home = PathBuf::from(env::var_os("HOME").expect("a test run has a HOME"));
        let path = path_from_env("VELODY_QUEUE_A_VARIABLE_NOBODY_SETS", |h| h.join("x"));
        assert_eq!(path.unwrap(), home.join("x"));
    }

    #[test]
    fn config_failures_exit_2() {
        assert_eq!(ConfigError::BadPort("x".into()).exit_code(), 2);
        assert_eq!(
            ConfigError::EmptyToken {
                path: PathBuf::new()
            }
            .exit_code(),
            2
        );
        assert_eq!(
            ConfigError::TokenUnavailable {
                path: PathBuf::new(),
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "missing"),
            }
            .exit_code(),
            2
        );
    }
}
