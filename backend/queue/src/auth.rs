use std::collections::HashMap;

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

/// Bounded nonce cache. A nonce is given up only when its place is needed, and then only
/// one whose request the clock now puts outside the window.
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

    /// Whether `nonce` is taken for a request that is valid until `valid_until`. Its first
    /// user keeps it while the window is open. A replay carries the same signed time and is
    /// known by it, so a clock that went forward and came back frees none.
    pub(crate) fn holds(&self, nonce: [u8; 16], valid_until: i64, now: i64) -> bool {
        self.entries
            .get(&nonce)
            .is_some_and(|until| *until >= now || *until == valid_until)
    }

    /// Admit a decoded nonce valid until `valid_until`; false on reuse within
    /// the window or when no place can be made.
    pub fn admit(&mut self, nonce: [u8; 16], valid_until: i64, now: i64) -> bool {
        if self.holds(nonce, valid_until, now) {
            return false;
        }
        if self.entries.len() >= self.capacity {
            self.entries.retain(|_, until| *until >= now);
        }
        if self.entries.len() >= self.capacity {
            // The request time was one window before its expiry. Give up only a
            // nonce whose request is more than one window ahead of the clock now.
            let latest = now.saturating_add(WINDOW_SECS.saturating_mul(2));
            let ahead = self
                .entries
                .iter()
                .find_map(|(key, until)| (*until > latest).then_some(*key));
            if let Some(ahead) = ahead {
                self.entries.remove(&ahead);
            }
        }
        if self.entries.len() >= self.capacity {
            return false;
        }
        self.entries.insert(nonce, valid_until);
        true
    }
}

/// The proof headers of one request. The time and the signature have one spelling: decimal
/// seconds without a sign, space or leading zero, and lowercase hex. A nonce is its bytes,
/// in either case. Anything else is the same refusal as a wrong signature. This does not
/// reserve a nonce.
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
        || sig.bytes().any(|b| b.is_ascii_uppercase())
        || (time.starts_with('0') && time != "0")
        || !time.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    // Whether the time is in the window is said only to a caller whose signature holds.
    let time_secs: i64 = time.parse().ok()?;
    Some(Credentials {
        time,
        nonce,
        time_secs,
        nonce_bytes: hex_decode(nonce)?.try_into().ok()?,
        signature: hex_decode(sig)?,
    })
}

/// A proof that was verified against the request, but has not reserved its nonce.
pub(crate) struct VerifiedNonce {
    bytes: [u8; 16],
    time_secs: i64,
}

impl VerifiedNonce {
    /// Whether a request with this nonce was admitted in its window.
    pub(crate) fn spent(&self, cache: &NonceCache) -> bool {
        cache.holds(self.bytes, self.valid_until(), now_secs())
    }

    fn valid_until(&self) -> i64 {
        self.time_secs.saturating_add(WINDOW_SECS)
    }

    /// Reserve the nonce until its window ends; false once that window passed or the
    /// cache is full.
    pub(crate) fn admit(&self, cache: &mut NonceCache) -> bool {
        let now = now_secs();
        now.abs_diff(self.time_secs) <= WINDOW_SECS as u64
            && cache.admit(self.bytes, self.valid_until(), now)
    }

    /// Give the nonce back when the request that reserved it was not handled.
    pub(crate) fn release(&self, cache: &mut NonceCache) {
        if cache.entries.get(&self.bytes) == Some(&self.valid_until()) {
            cache.entries.remove(&self.bytes);
        }
    }
}

pub(crate) fn authenticate<'a>(
    key: &[u8; 32],
    method: &str,
    target: &str,
    credentials: Credentials<'a>,
    body: &[u8],
) -> Option<(&'a str, VerifiedNonce)> {
    let Credentials {
        time,
        nonce,
        time_secs,
        nonce_bytes,
        signature,
    } = credentials;
    let mut mac = hmac(key);
    mac.update(signed_text(method, target, time, nonce, body).as_bytes());
    mac.verify_slice(&signature).ok()?;
    (now_secs().abs_diff(time_secs) <= WINDOW_SECS as u64).then_some((
        nonce,
        VerifiedNonce {
            bytes: nonce_bytes,
            time_secs,
        },
    ))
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
            cache.holds([1; 16], 3730, 100),
            "a lookup alone keeps the nonce"
        );
        assert!(
            cache.admit([2; 16], 130, 100),
            "the hour-ahead nonce gave its place"
        );
        assert!(!cache.admit([2; 16], 131, 101), "the new one is kept");
        assert!(cache.admit([2; 16], 162, 132), "until its window is over");
    }

    #[test]
    fn a_clock_step_back_and_forward_does_not_free_a_nonce_when_there_is_room() {
        let mut cache = NonceCache::new(3);
        let nonce = [1; 16];
        assert!(cache.admit(nonce, 1030, 1000));
        assert!(cache.admit([2; 16], 930, 900));
        assert!(
            !cache.admit(nonce, 1030, 970),
            "the same request is valid again"
        );
        assert!(!cache.admit(nonce, 1030, 1030), "the last valid second");
        assert!(cache.admit(nonce, 1061, 1031), "the first window is over");
    }

    #[test]
    fn a_clock_step_forward_and_back_does_not_free_a_nonce_when_there_is_room() {
        let mut cache = NonceCache::new(3);
        let nonce = [1; 16];
        assert!(cache.admit(nonce, 1030, 1000));
        assert!(cache.admit([2; 16], 2030, 2000));
        assert!(!cache.holds(nonce, 2031, 2001), "free for another request");
        assert!(
            !cache.admit(nonce, 1030, 1001),
            "the same request is valid again"
        );
    }

    #[test]
    fn hex_decode_accepts_both_cases_for_the_same_bytes() {
        assert_eq!(hex_decode("ab"), hex_decode("AB"));
        assert_eq!(hex_decode("zz"), None);
        assert_eq!(hex_decode("abc"), None);
    }
}
