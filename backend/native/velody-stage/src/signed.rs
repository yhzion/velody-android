use crate::config::Config;
use std::path::PathBuf;
use velody_logic::{podcast_media, sys};

pub(crate) const PREFIX: &[u8] = podcast_media::PREFIX.as_bytes();

pub(crate) fn authorized_file(config: &Config, target: &[u8]) -> Option<PathBuf> {
    let target = String::from_utf8_lossy(target);
    let id = podcast_media::authorized(&target, sys::now_secs(), || std::fs::read(&config.podcast_key).ok()).ok().flatten()?;
    Some(config.podcasts.join(format!("{id}.m4a")))
}
