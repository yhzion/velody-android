//! Who may connect without the token (`access.py`): the devices he has named by their address, and nobody until he
//! has. The rules are `velody_logic::access`; here are the files, and the token beside them (`load_token`).

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use velody_logic::access::{Network, Unreadable, networks};
use velody_logic::py::text;
use velody_out::net::SecretString;

use crate::config::Config;

/// What cannot be read is an error, never a guess.
#[derive(Debug)]
pub enum Wrong {
    File(PathBuf, io::Error),
    /// Others than its owner can write it.
    Open(PathBuf),
    Network(Unreadable),
    Random(getrandom::Error),
}

impl fmt::Display for Wrong {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(file, why) => write!(out, "{}: {why}", file.display()),
            Self::Open(file) => write!(out, "{} can be written by others than its owner: chmod 600 it", file.display()),
            Self::Network(Unreadable(net)) => write!(out, "{net:?} does not appear to be an IPv4 or IPv6 network"),
            Self::Random(why) => write!(out, "no random bytes: {why}"),
        }
    }
}

impl std::error::Error for Wrong {}

fn about(file: &Path) -> impl FnOnce(io::Error) -> Wrong {
    move |why| Wrong::File(file.to_owned(), why)
}

/// Read at the start who is trusted: one address or network per line of the file, or what `VELODY_TRUSTED_NETS` lists,
/// comma separated, in its place (nobody, when it is set to nothing).
///
/// # Errors
///
/// When the file or a line of it cannot be read, or others can write the file.
pub fn load(config: &Config) -> Result<Vec<Network>, Wrong> {
    let read = match &config.trusted_nets {
        Some(listed) => networks(listed.split(',')),
        None => networks(text::splitlines(&lines(&config.nets_file)?).iter().map(String::as_str)),
    };
    read.map_err(Wrong::Network)
}

fn lines(file: &Path) -> Result<String, Wrong> {
    let mut opened = match File::open(file) {
        Ok(opened) => opened,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(why) => return Err(about(file)(why)),
    };
    if opened.metadata().map_err(about(file))?.mode() & 0o022 != 0 {
        return Err(Wrong::Open(file.to_owned()));
    }
    let mut all = String::new();
    opened.read_to_string(&mut all).map_err(about(file))?;
    Ok(all)
}

/// The token of the gateway; one is made when there is none.
///
/// # Errors
///
/// When the file cannot be read or made.
pub fn token(file: &Path) -> Result<SecretString, Wrong> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder).map_err(about(folder))?;
    }
    if !file.exists() {
        let mut bytes = [0; 24];
        getrandom::fill(&mut bytes).map_err(Wrong::Random)?;
        let mut new = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file).map_err(about(file))?;
        new.write_all(URL_SAFE_NO_PAD.encode(bytes).as_bytes()).map_err(about(file))?;
    }
    let token = fs::read_to_string(file).map_err(about(file))?;
    Ok(SecretString::new(text::strip(&token)))
}
