//! What `job_queue.py` asks of the job queue and keeps in its outbox file, and the files of `podcast_media.py`. What the bytes
//! mean stands in `velody_logic::{job_queue, podcast_media}`.

mod desk;
mod wire;

pub use desk::{Desk, DiskError, load, save};
pub use wire::{Line, Lost, Reply, Why, call, health};

use std::io;
use std::path::{Path, PathBuf};
use velody_logic::py::num;
use velody_logic::{mac, podcast_media, sys};

const DEFAULT_PORT: u16 = 8123;

/// The port of the queue on this machine: `VELODY_QUEUE_PORT`, or the usual one.
pub fn port() -> io::Result<u16> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "VELODY_QUEUE_PORT is no port");
    match sys::env_var("VELODY_QUEUE_PORT") {
        Ok(text) => num::int_of(&text).ok().and_then(|port| u16::try_from(port).ok()).ok_or_else(bad),
        Err(std::env::VarError::NotPresent) => Ok(DEFAULT_PORT),
        Err(std::env::VarError::NotUnicode(_)) => Err(bad()),
    }
}

fn home() -> io::Result<PathBuf> {
    std::env::home_dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "there is no home folder"))
}

/// The file of the gateway's token, from which the queue's key and the key of playback links come.
pub fn token_file() -> io::Result<PathBuf> {
    match std::env::var_os("VELODY_GATEWAY_TOKEN_FILE").filter(|value| !value.is_empty()) {
        Some(value) => Ok(value.into()),
        None => Ok(home()?.join(".config/velody/gateway.token")),
    }
}

/// The token itself, without the white space around it; none is an error.
pub fn token(file: &Path) -> io::Result<Vec<u8>> {
    let token = mac::stripped(&std::fs::read(file)?).to_vec();
    if token.is_empty() {
        return Err(io::Error::other("the token file is empty"));
    }
    Ok(token)
}

/// Where the episodes lie.
pub fn podcasts() -> io::Result<PathBuf> {
    Ok(home()?.join(".local/share/velody/podcasts"))
}

pub fn episode_file(folder: &Path, episode: &str) -> Option<PathBuf> {
    podcast_media::is_episode(episode).then(|| folder.join(format!("{episode}.m4a")))
}

/// A link by which a phone plays the episode for two hours from now; `None`: the id is none.
pub fn playback_url(origin: &str, episode: &str, key: &[u8]) -> io::Result<Option<String>> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(io::Error::other)?;
    Ok(podcast_media::playback_url(origin, episode, key, sys::now_secs(), &mac::hex(&nonce)))
}

/// `uuid4().hex`, of which order keys and nonces are made.
pub fn uuid4_hex() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let [_, _, _, _, _, _, version, _, variant, ..] = &mut bytes;
    *version = (*version & 0x0f) | 0x40;
    *variant = (*variant & 0x3f) | 0x80;
    Ok(mac::hex(&bytes))
}
