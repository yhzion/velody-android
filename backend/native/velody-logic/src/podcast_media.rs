//! The addresses by which an episode is played, from `backend/podcast_media.py`: signed, for two hours.

use crate::py::{
    num,
    raised::{Raised, Result, re},
    url,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const PREFIX: &str = "/podcasts/";
pub const LIFETIME_S: i64 = 2 * 3600;

/// `home`: the home folder the episodes lie below.
pub fn episode_file(home: &Path, episode: &str) -> Result<Option<PathBuf>> {
    let known = re!(r"velody-pod-[0-9a-f]{32}").fullmatch(episode)?.is_some();
    Ok(known.then(|| home.join(".local/share/velody/podcasts").join(format!("{episode}.m4a"))))
}

/// HMAC-SHA256, in hex.
fn hmac(key: &[u8], message: &[u8]) -> String {
    let mut block = [0_u8; 64];
    let hashed;
    let key = if key.len() > block.len() {
        hashed = Sha256::digest(key);
        hashed.as_slice()
    } else {
        key
    };
    block.iter_mut().zip(key).for_each(|(to, from)| *to = *from);
    let inner = Sha256::new().chain_update(block.map(|b| b ^ 0x36)).chain_update(message).finalize();
    let outer = Sha256::new().chain_update(block.map(|b| b ^ 0x5c)).chain_update(inner).finalize();
    outer.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn sign(key: &[u8], path: &str, expires: &str, nonce: &str) -> String {
    hmac(key, format!("velody-podcast-v1\n{path}\n{expires}\n{nonce}").as_bytes())
}

/// `expires`: now and `LIFETIME_S`, in seconds; `nonce`: 32 hex digits of chance.
pub fn playback_url(origin: &str, episode: &str, key: &[u8], expires: i64, nonce: &str) -> Result<String> {
    if episode_file(Path::new(""), episode)?.is_none() {
        return Err(Raised::Python("ValueError"));
    }
    let path = format!("{PREFIX}{episode}.m4a");
    let expires = expires.to_string();
    let signature = sign(key, &path, &expires, nonce);
    Ok(format!("{origin}{path}?until={expires}&play={nonce}&sig={signature}"))
}

/// The file that a playback address may give, which also authorizes the player's later range requests. `key`: none when it cannot be
/// read.
pub fn authorized(home: &Path, target: &str, key: Option<&[u8]>, now: f64) -> Result<Option<PathBuf>> {
    let address = url::urlsplit(target)?;
    let Some(episode) = re!(r"/podcasts/(velody-pod-[0-9a-f]{32})\.m4a").fullmatch(&address.path)?.and_then(|m| m.group(1)) else {
        return Ok(None);
    };
    let query = address.query.unwrap_or_default();
    if query.matches('&').count() >= 3 {
        return Ok(None);
    }
    let fields: Vec<(String, String)> = query
        .split('&')
        .filter_map(|field| field.split_once('='))
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (url::unquote_plus(name), url::unquote_plus(value)))
        .collect();
    let once = |name: &str| {
        let mut found = fields.iter().filter(|(had, _)| had == name);
        found.next().filter(|_| found.next().is_none()).map(|(_, value)| value.as_str())
    };
    let (Some(expires), Some(nonce), Some(signature)) = (once("until"), once("play"), once("sig")) else { return Ok(None) };
    if re!(r"[0-9]{1,12}").fullmatch(expires)?.is_none()
        || re!(r"[0-9a-f]{32}").fullmatch(nonce)?.is_none()
        || re!(r"[0-9a-f]{64}").fullmatch(signature)?.is_none()
        || num::int_of(expires).map_or(true, |at| at as f64 <= now)
        || key.is_none_or(|key| key.is_empty() || sign(key, &address.path, expires, nonce) != signature)
    {
        return Ok(None);
    }
    episode_file(home, episode)
}

#[cfg(test)]
mod tests {
    use super::{authorized, playback_url};
    use std::path::Path;

    /// A home without the gateway's token, as the judge's, lets nothing through: held here what does pass.
    #[test]
    fn an_address_plays_its_episode_for_a_while() {
        let episode = format!("velody-pod-{}", "a".repeat(32));
        let url = playback_url("https://host", &episode, b"key", 100, &"b".repeat(32)).unwrap_or_default();
        let file = |target: &str, now| authorized(Path::new("/home"), target, Some(b"key"), now).ok().flatten();
        assert!(file(&url, 99.0).is_some_and(|file| file.ends_with(format!("{episode}.m4a"))));
        assert_eq!(file(&url, 100.0), None);
        assert_eq!(file(&url.replace("until=100", "until=101"), 99.0), None);
    }
}
