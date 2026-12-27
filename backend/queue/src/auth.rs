use std::collections::HashMap;
use std::sync::Mutex;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

pub const WINDOW_SECS: i64 = 30;
pub const NONCE_HEX_LEN: usize = 32;
pub const SIGNATURE_HEX_LEN: usize = 64;
pub const NONCE_CAPACITY: usize = 4096;

type HmacSha256 = Hmac<Sha256>;

#[expect(
    clippy::expect_used,
    reason = "Hmac<Sha256>::new_from_slice accepts every key length; its error is unreachable"
)]
fn hmac(key: &[u8]) -> HmacSha256 {
    HmacSha256::new_from_slice(key).expect("hmac accepts any key length")
}

pub fn derive_key(token: &[u8]) -> [u8; 32] {
    let mut mac = hmac(token);
    mac.update(b"velody-queue-key-v1");
    let mut key = [0u8; 32];
    key.copy_from_slice(&mac.finalize().into_bytes());
    key
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => byte.checked_sub(b'0'),
        b'a'..=b'f' => byte.checked_sub(b'a')?.checked_add(10),
        b'A'..=b'F' => byte.checked_sub(b'A')?.checked_add(10),
        _ => None,
    }
}

pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some((hex_digit(pair[0])? << 4) | hex_digit(pair[1])?))
        .collect()
}

pub fn signed_text(method: &str, target: &str, time: &str, nonce: &str, body: &[u8]) -> String {
    [
        "velody-queue-request-v1",
        method,
        target,
        time,
        nonce,
        &sha256_hex(body),
    ]
    .join("\n")
}

pub fn compute_signature(key: &[u8; 32], text: &str) -> [u8; 32] {
    let mut mac = hmac(key);
    mac.update(text.as_bytes());
    let mut sig = [0u8; 32];
    sig.copy_from_slice(&mac.finalize().into_bytes());
    sig
}

pub fn proof_hex(key: &[u8; 32], nonce: &str) -> String {
    hex_encode(&compute_signature(
        key,
        &format!("velody-queue-answer-v1\n{nonce}"),
    ))
}

pub fn now_secs() -> i64 {
    crate::sys::now_secs()
}

/// Bounded nonce cache. When it holds `capacity` unexpired nonces a new one is
/// refused instead of evicting an unexpired entry, so a replay is never freed early.
pub struct NonceCache {
    entries: HashMap<[u8; 16], i64>,
    capacity: usize,
}

impl NonceCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(capacity.min(1024)),
            capacity,
        }
    }

    /// Admit a decoded nonce valid until `valid_until`; false on reuse within
    /// the window or when the cache is full of unexpired entries.
    pub fn admit(&mut self, nonce: [u8; 16], valid_until: i64, now: i64) -> bool {
        // A nonce valid beyond `now + 2 * WINDOW_SECS` came from a clock that has gone
        // back; dropping it is safe: its request is outside the window, refused anyway.
        self.entries.retain(|_, until| {
            *until >= now && *until <= now.saturating_add(WINDOW_SECS.saturating_mul(2))
        });
        if self.entries.contains_key(&nonce) || self.entries.len() >= self.capacity {
            return false;
        }
        self.entries.insert(nonce, valid_until);
        true
    }
}

/// Parse the proof headers before waiting for the body. This does not reserve a nonce.
pub(crate) struct Credentials<'a> {
    time: &'a str,
    nonce: &'a str,
    time_secs: i64,
    nonce_bytes: [u8; 16],
    signature: Vec<u8>,
}

pub(crate) fn credentials(headers: &axum::http::HeaderMap) -> Option<Credentials<'_>> {
    let time = header_value(headers, "x-velody-time")?;
    let nonce = header_value(headers, "x-velody-nonce")?;
    let sig = header_value(headers, "authorization")?.strip_prefix("Velody-Queue ")?;
    if nonce.len() != NONCE_HEX_LEN
        || sig.len() != SIGNATURE_HEX_LEN
        || !time.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let time_secs: i64 = time.parse().ok()?;
    if now_secs().abs_diff(time_secs) > WINDOW_SECS as u64 {
        return None;
    }
    Some(Credentials {
        time,
        nonce,
        time_secs,
        nonce_bytes: hex_decode(nonce)?.try_into().ok()?,
        signature: hex_decode(sig)?,
    })
}

/// Verify one request. On success returns the nonce exactly as received, which
/// the proof is computed over. A refused call caches no nonce.
pub(crate) fn authenticate(
    key: &[u8; 32],
    nonces: &Mutex<NonceCache>,
    method: &str,
    target: &str,
    credentials: Credentials<'_>,
    body: &[u8],
) -> Option<String> {
    let Credentials {
        time,
        nonce,
        time_secs,
        nonce_bytes,
        signature,
    } = credentials;
    let mut mac = hmac(key);
    mac.update(signed_text(method, target, time, nonce, body).as_bytes());
    if mac.verify_slice(&signature).is_err() {
        return None;
    }
    let mut cache = nonces.lock().ok()?;
    let now = now_secs();
    if now.abs_diff(time_secs) > WINDOW_SECS as u64
        || !cache.admit(nonce_bytes, time_secs.saturating_add(WINDOW_SECS), now)
    {
        return None;
    }
    drop(cache);
    Some(nonce.to_owned())
}

fn header_value<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &[u8] = b"made-up-example-token-0123456789";
    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn worked_example_matches_criteria() {
        let key = derive_key(TOKEN);
        assert_eq!(
            hex_encode(&key),
            "2357073f0d7d33f30dc34b304857cc54f3514d4f812750478202a7e358741fee"
        );
        let text = signed_text("GET", "/v1/health", "1769516400", NONCE, b"");
        assert_eq!(
            text,
            "velody-queue-request-v1\nGET\n/v1/health\n1769516400\n0123456789abcdef0123456789abcdef\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_encode(&compute_signature(&key, &text)),
            "6d2fd306c052853e5cc09e9e7a4cdd6ea56b90e9a829f5a34c995b902f1a8a55"
        );
        assert_eq!(
            proof_hex(&key, NONCE),
            "a361147fe86f45c484b928af5cff4fe03a69e9aacdd91fd3e0002c8dba92c326"
        );
    }

    #[test]
    fn nonce_reuse_rejected_through_window_border() {
        let mut cache = NonceCache::new(8);
        let nonce = [7u8; 16];
        assert!(cache.admit(nonce, 130, 100));
        assert!(
            !cache.admit(nonce, 160, 130),
            "same nonce at time+30 stays refused"
        );
        assert!(cache.admit(nonce, 161, 131), "window expired at time+31");
        assert!(!cache.admit(nonce, 200, 131));
    }

    #[test]
    fn nonce_cache_refuses_when_full_instead_of_forgetting() {
        let mut cache = NonceCache::new(2);
        assert!(cache.admit([1; 16], 130, 100));
        assert!(cache.admit([2; 16], 130, 100));
        assert!(
            !cache.admit([3; 16], 130, 100),
            "full cache refuses a new nonce"
        );
        assert!(cache.admit([3; 16], 161, 131), "expired entries free room");
    }

    #[test]
    fn clock_gone_back_drops_nonces_that_cannot_be_replayed() {
        let mut cache = NonceCache::new(1);
        assert!(cache.admit([1; 16], 3730, 3700));
        assert!(
            cache.admit([2; 16], 130, 100),
            "the hour-ahead nonce gave its place"
        );
        assert!(!cache.admit([2; 16], 131, 101), "the new one is kept");
        assert!(cache.admit([2; 16], 162, 132), "until its window is over");
    }

    #[test]
    fn hex_decode_accepts_both_cases_for_the_same_bytes() {
        assert_eq!(hex_decode("ab"), hex_decode("AB"));
        assert_eq!(hex_decode("zz"), None);
        assert_eq!(hex_decode("abc"), None);
    }
}
