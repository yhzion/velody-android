//! HMAC-SHA-256 as Python's `hmac.digest` makes it, and the key as a token file holds it.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::fmt::Write;
use subtle::ConstantTimeEq;

/// `bytes.strip()`: ASCII white space, the vertical tab included.
pub fn stripped(bytes: &[u8]) -> &[u8] {
    const SPACE: &[u8] = b" \t\n\r\x0b\x0c";
    let start = bytes.iter().position(|b| !SPACE.contains(b)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|b| !SPACE.contains(b)).map_or(start, |i| i.saturating_add(1));
    bytes.get(start..end).unwrap_or_default()
}

#[expect(clippy::expect_used, reason = "Hmac<Sha256>::new_from_slice accepts every key length; its error is unreachable")]
pub fn digest(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

/// Lowercase, as `bytes.hex()`.
pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        // Writing into a String cannot fail.
        if write!(text, "{byte:02x}").is_err() {
            break;
        }
    }
    text
}

/// `hashlib.sha256(bytes).hexdigest()`
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&<Sha256 as sha2::Digest>::digest(bytes))
}

/// `hmac.compare_digest`: the time it takes does not say where two tags part.
pub fn same(shown: &str, right: &str) -> bool {
    bool::from(shown.as_bytes().ct_eq(right.as_bytes()))
}
