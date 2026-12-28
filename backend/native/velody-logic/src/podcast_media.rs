//! `podcast_media.py`: the signed link by which a phone plays an episode. Signed by the gateway, checked by the stage.

use crate::{director, mac};

pub const PREFIX: &str = "/podcasts/";
const LIFETIME_S: u64 = 2 * 3600;

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// `velody-pod-` and 32 lowercase hex digits.
pub fn is_episode(id: &str) -> bool {
    id.strip_prefix("velody-pod-").is_some_and(|rest| is_hex(rest, 32))
}

pub fn signature(key: &[u8], path: &str, expires: &str, nonce: &str) -> String {
    mac::hex(&mac::digest(key, format!("velody-podcast-v1\n{path}\n{expires}\n{nonce}").as_bytes()))
}

/// A link that holds for two hours from `now`; `None`: the id is none. `nonce` is 32 random hex digits.
pub fn playback_url(origin: &str, episode: &str, key: &[u8], now: u64, nonce: &str) -> Option<String> {
    if !is_episode(episode) {
        return None;
    }
    let path = format!("{PREFIX}{episode}.m4a");
    let expires = now.saturating_add(LIFETIME_S).to_string();
    let tag = signature(key, &path, &expires, nonce);
    Some(format!("{origin}{path}?until={expires}&play={nonce}&sig={tag}"))
}

/// The episode a request target may play, with its link still good at `now`; its file is `<id>.m4a`. One temporary link also
/// authorizes the player's range requests that follow. `key` is asked only for a link that could be right; `None`: there is none.
/// A target that is no address is `urlsplit`'s `ValueError`.
pub fn authorized(target: &str, now: u64, key: impl FnOnce() -> Option<Vec<u8>>) -> director::Result<Option<String>> {
    let url = director::split_url(target)?;
    Ok(admitted(&url, now, key))
}

fn admitted(url: &director::Address, now: u64, key: impl FnOnce() -> Option<Vec<u8>>) -> Option<String> {
    let id = url.path.strip_prefix(PREFIX)?.strip_suffix(".m4a")?;
    // `parse_qs(max_num_fields=3)`: every field counts, the empty ones too.
    if !is_episode(id) || url.query.split('&').count() != 3 {
        return None;
    }
    let (mut until, mut play, mut sig) = (None, None, None);
    for (name, value) in form_urlencoded::parse(url.query.as_bytes()).filter(|(_, value)| !value.is_empty()) {
        let field = match name.as_ref() {
            "until" => &mut until,
            "play" => &mut play,
            "sig" => &mut sig,
            _ => return None,
        };
        if field.replace(value).is_some() {
            return None;
        }
    }
    let (until, play, sig) = (until?, play?, sig?);
    if until.len() > 12 || !until.bytes().all(|b| b.is_ascii_digit()) || !is_hex(&play, 32) || !is_hex(&sig, 64) {
        return None;
    }
    if until.parse::<u64>().ok()? <= now {
        return None;
    }
    let key = key()?;
    let key = mac::stripped(&key);
    (!key.is_empty() && mac::same(&sig, &signature(key, &url.path, &until, &play))).then(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "velody-pod-abababababababababababababababab";
    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn a_signed_link_plays_its_episode_until_it_runs_out() {
        let link = playback_url("http://made-up:8122", ID, b"key", 1000, NONCE).expect("an id");
        let key = || Some(b" key\n".to_vec());
        let plays = |link: &str, now, key: &dyn Fn() -> Option<Vec<u8>>| authorized(link, now, key).ok().flatten();
        assert_eq!(plays(&link, 1000, &key), Some(ID.to_owned()));
        assert_eq!(plays(&link, 1000 + LIFETIME_S, &key), None, "run out");
        assert_eq!(plays(&link, 1000, &|| Some(b"other".to_vec())), None, "another key");
        assert_eq!(plays(&format!("{link}&x=1"), 1000, &key), None, "a fourth field");
        assert_eq!(plays(&link.replace("velody-pod-ab", "velody-pod-ba"), 1000, &key), None, "another episode");
        assert_eq!(playback_url("o", "velody-pod-AB", b"key", 0, NONCE), None);
    }
}
