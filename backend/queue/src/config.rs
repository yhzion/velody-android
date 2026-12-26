use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const DEFAULT_PORT: u16 = 8123;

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
        let port = match env::var("VELODY_QUEUE_PORT") {
            Ok(value) => parse_port(&value)?,
            Err(env::VarError::NotPresent) => DEFAULT_PORT,
            Err(env::VarError::NotUnicode(_)) => Err(ConfigError::BadPort("not UTF-8".into()))?,
        };
        let _ = env::var_os("VELODY_QUEUE_UNIT_PREFIX");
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
