use crate::{Settings, gate};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

pub const PREFIX: &[u8] = b"/podcasts/";

pub fn authorized_file(settings: &Settings, url: &gate::Url<'_>) -> Option<PathBuf> {
    let path = std::str::from_utf8(url.path).ok()?;
    let name = path.strip_prefix("/podcasts/")?;
    let id = name.strip_prefix("velody-pod-")?.strip_suffix(".m4a")?;
    if !hex(id, 32) || url.query.split(|b| *b == b'&').count() != 3 {
        return None;
    }
    let (mut until, mut play, mut sig) = (None, None, None);
    for (key, value) in gate::query(url.query) {
        let field = match key.as_ref() {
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
    if until.len() > 12 || !until.bytes().all(|b| b.is_ascii_digit()) || !hex(&play, 32) || !hex(&sig, 64) {
        return None;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if until.parse::<u64>().ok()? <= now {
        return None;
    }
    let key = std::fs::read(&settings.podcast_key).ok()?;
    let key = gate::trim_key(&key);
    if key.is_empty() {
        return None;
    }
    let right = gate::mac(key, format!("velody-podcast-v1\n{path}\n{until}\n{play}").as_bytes())?;
    if !bool::from(sig.as_bytes().ct_eq(right.as_bytes())) {
        return None;
    }
    Some(settings.podcasts.join(name))
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
