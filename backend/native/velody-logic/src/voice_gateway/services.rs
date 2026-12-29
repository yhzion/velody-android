//! What the ear and the synthesis are asked, and how what they answer is read (`stt_transcribe`, `tts_synthesize`).

use super::{sound::SAMPLE_RATE, wave};
use crate::py::{num, text, value};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::fmt;

/// So many sounds are kept; beyond that all are forgotten before the next one is kept.
pub const SOUNDS_KEPT: usize = 64;

/// Why an answer of the ear or of the synthesis cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unusable(pub &'static str);

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Unusable {}

/// What the ear is asked. With `words`, names and terms that are likely to occur, it is what is said around him, and the recogniser
/// keeps no trace of it in its log.
pub fn ear_request(wav: &[u8], words: Option<&str>) -> String {
    let mut body = String::from("{\"audio_wav_b64\": \"");
    STANDARD.encode_string(wav, &mut body);
    body.push('"');
    if let Some(words) = words {
        body.push_str(", \"words\": ");
        num::json_ascii(words, &mut body);
        body.push_str(", \"private\": true");
    }
    body.push('}');
    body
}

pub fn synth_request(said: &str) -> String {
    let mut body = String::from("{\"text\": ");
    num::json_ascii(said, &mut body);
    body.push('}');
    body
}

fn answer(bytes: &[u8]) -> Result<Value, Unusable> {
    std::str::from_utf8(bytes).ok().and_then(|text| serde_json::from_str(text).ok()).ok_or(Unusable("the answer is no JSON"))
}

/// What was heard: the `text` of the ear's answer as Python's `str` tells it; nothing when it is missing or empty.
pub fn heard(bytes: &[u8]) -> Result<String, Unusable> {
    let Value::Object(mut fields) = answer(bytes)? else {
        return Err(Unusable("the ear did not answer with an object"));
    };
    Ok(match fields.remove("text") {
        Some(Value::String(said)) => said,
        Some(other) if value::truthy(&other) => value::str(&other),
        _ => String::new(),
    })
}

/// Where the sound lies that the synthesis has made: the `url` of its answer put behind the service's own address. Refused is what
/// `urllib` refused: what would change the host or the port, and what cannot stand in a request line.
pub fn sound_address(base: &str, bytes: &[u8]) -> Result<String, Unusable> {
    let answer = answer(bytes)?;
    let Some(url) = answer.get("url").and_then(Value::as_str) else {
        return Err(Unusable("the synthesis named no sound"));
    };
    // Spaces before the path count to the port, and Python's `int` reads a number with spaces around it.
    let url = text::rstrip(url).trim_start_matches([' ', '\t']);
    let sent = url.split_once('#').map_or(url, |(sent, _)| sent);
    if !(sent.is_empty() || sent.starts_with(['/', '?'])) || !sent.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(Unusable("the synthesis named an address that cannot be asked"));
    }
    Ok(format!("{base}{url}"))
}

fn sample(pair: &[u8; 2]) -> f32 {
    f32::from(i16::from_le_bytes(*pair)) / 32768.0
}

/// The WAV file of the synthesis as samples at [`SAMPLE_RATE`], -1..1. The frames are taken as 16-bit samples of one channel,
/// whatever the header says of width and channels.
pub fn spoken(file: &[u8]) -> Result<Vec<f32>, Unusable> {
    let (data, rate) = wave::frames(file)?;
    let (pairs, odd) = data.as_chunks::<2>();
    if !odd.is_empty() {
        return Err(Unusable("the sound ends in half a sample"));
    }
    if rate == SAMPLE_RATE { Ok(pairs.iter().map(sample).collect()) } else { resample(pairs, rate) }
}

/// `np.interp(np.linspace(0, n - 1, int(n * 24000 / rate)), np.arange(n), pcm)`: straight lines between neighbours, the first and
/// the last sample staying where they are. Reckoned in the same order as `numpy`, so that every bit is the same.
fn resample(pairs: &[[u8; 2]], rate: u32) -> Result<Vec<f32>, Unusable> {
    let count = usize::try_from(rate)
        .ok()
        .zip(usize::try_from(SAMPLE_RATE).ok())
        .and_then(|(rate, ours)| pairs.len().checked_mul(ours)?.checked_div(rate))
        .ok_or(Unusable("a rate that nothing can be brought from"))?;
    let last = pairs.len().checked_sub(1).ok_or(Unusable("no sound to bring to another rate"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_why| Unusable("too much sound"))?;
    let step = if count > 1 { last as f64 / count.saturating_sub(1) as f64 } else { 0.0 };
    let at = |n: usize| pairs.get(n).map_or(0.0, |pair| f64::from(sample(pair)));
    let mut before = 0_usize;
    for k in 0..count {
        // The end is the last sample itself, not what the steps add up to.
        let x = if k > 0 && k.saturating_add(1) == count { last as f64 } else { k as f64 * step };
        while before < last && before.saturating_add(1) as f64 <= x {
            before = before.saturating_add(1);
        }
        let low = at(before);
        let between = if before == last { low } else { (at(before.saturating_add(1)) - low) * (x - before as f64) + low };
        out.push(num::to_f32(between));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_cannot_send_the_fetch_elsewhere() {
        for url in ["@elsewhere.example/a.wav", ".elsewhere.example/a.wav", "1/a.wav", "/a b.wav", "/\r\nX: y"] {
            let answer = serde_json::json!({ "url": url }).to_string();
            assert!(sound_address("http://127.0.0.1:18765", answer.as_bytes()).is_err(), "{url:?}");
        }
    }
}
