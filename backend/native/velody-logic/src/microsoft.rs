//! His company account at Microsoft 365, from `backend/microsoft.py`: the name he signed in with, and the times and people of what is read.

use crate::agent_reach::line;
use crate::company_read::{came, who};
use crate::py::{date::DateTime, raised::Result, value};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Before the id of a mail: which way it leads back.
pub const ID: &str = "microsoft:";

/// `base64.urlsafe_b64decode`, which passes over what is no digit and asks for whole padding.
fn decode(written: &str) -> Option<Vec<u8>> {
    let (mut out, mut held, mut at, mut pads) = (Vec::with_capacity(written.len()), 0_u8, 0_u8, 0_u8);
    for c in written.bytes() {
        if c == b'=' {
            pads = pads.saturating_add(1);
            continue;
        }
        let digit = match c {
            b'A'..=b'Z' => c.wrapping_sub(b'A'),
            b'a'..=b'z' => c.wrapping_sub(b'a').wrapping_add(26),
            b'0'..=b'9' => c.wrapping_sub(b'0').wrapping_add(52),
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        pads = 0;
        match at {
            0 => held = digit,
            1 => {
                out.push(held.wrapping_shl(2) | digit >> 4);
                held = digit & 0x0f;
            }
            2 => {
                out.push(held.wrapping_shl(4) | digit >> 2);
                held = digit & 0x03;
            }
            _ => out.push(held.wrapping_shl(6) | digit),
        }
        at = at.wrapping_add(1) % 4;
    }
    (at == 0 || at >= 2 && at.saturating_add(pads) >= 4).then_some(out)
}

/// The address he has signed in with. The token has come straight from Microsoft, so its signature says nothing more.
pub fn name(id_token: &str) -> String {
    let read = || {
        let middle = id_token.split('.').nth(1).filter(|middle| middle.is_ascii())?;
        let padded = format!("{middle}{}", "=".repeat(middle.len().wrapping_neg() % 4));
        let bytes = decode(&padded)?;
        let claims: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()?;
        let name = claims.as_object()?.get("preferred_username").filter(|name| value::truthy(name));
        Some(line(&name.map(value::str).unwrap_or_default(), 80))
    };
    read().unwrap_or_default()
}

pub fn utc(at: DateTime) -> Result<String> {
    Ok(at.astimezone(&TimeZone::UTC)?.strftime("%Y-%m-%dT%H:%M:%SZ")?)
}

/// When a mail has come, as his clock has it.
pub fn at(received: &str) -> Result<DateTime> {
    came(received)
}

#[derive(Default, Deserialize, Serialize)]
pub struct Address {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
}

/// A sender or receiver as Graph writes one.
#[derive(Default, Deserialize)]
pub struct Person {
    #[serde(rename = "emailAddress", default)]
    pub email: Option<Address>,
}

pub fn whom(one: Option<&Person>) -> String {
    let email = one.and_then(|one| one.email.as_ref());
    let part = |part: fn(&Address) -> &Option<String>| email.and_then(|email| part(email).as_deref()).unwrap_or_default();
    who(part(|email| &email.name), part(|email| &email.address))
}
