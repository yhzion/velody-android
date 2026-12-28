//! What Velody's senses are asked and what their answers mean (`senses.py`).

use crate::{
    py::{num, value},
    voice_gateway::sound,
};
use base64::{
    Engine,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use serde_json::Value;
use std::fmt;

/// The numbers that stand for the meaning of one text.
pub const DIM: usize = 768;

/// Why an answer of the senses cannot be used. Recall tells them apart as the Python did by what it caught.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// No JSON, no base64, or not whole rows (`ValueError`).
    Answer,
    /// What was asked for is not there (`KeyError`).
    Missing,
    /// Something of another kind stands where it belongs (`TypeError`).
    Shape,
}

impl Unreadable {
    /// Whether whoever searches by meaning goes on with the letters.
    pub fn letters_must_do(self) -> bool {
        matches!(self, Self::Answer | Self::Missing)
    }
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Answer => "the answer of the senses cannot be read",
            Self::Missing => "the answer of the senses lacks what was asked for",
            Self::Shape => "the answer of the senses has another shape",
        })
    }
}

impl std::error::Error for Unreadable {}

/// 16-bit mono PCM of 24 kHz.
pub fn sound_request(audio: &[f32]) -> Vec<u8> {
    let mut body = Vec::with_capacity(audio.len().saturating_mul(2));
    sound::pcm16(audio, &mut body);
    body
}

pub fn mean_request(texts: &[&str], question: bool) -> String {
    let mut body = String::from("{\"texts\": [");
    for (n, text) in texts.iter().enumerate() {
        if n > 0 {
            body.push_str(", ");
        }
        num::json_ascii(text, &mut body);
    }
    body.push_str(if question { "], \"question\": true}" } else { "], \"question\": false}" });
    body
}

/// Python's `json.loads` takes a byte order mark when it is handed bytes.
fn json(answer: &[u8]) -> Result<Value, Unreadable> {
    serde_json::from_slice(answer.strip_prefix(b"\xef\xbb\xbf").unwrap_or(answer)).map_err(|_why| Unreadable::Answer)
}

/// The share of the time in which each kind of sound can be heard, in the order the senses name them.
pub fn sounds(answer: &[u8]) -> Result<Vec<(String, f64)>, Unreadable> {
    let Value::Object(fields) = json(answer)? else {
        return Err(Unreadable::Shape);
    };
    fields.into_iter().map(|(name, share)| value::number(&share).map(|share| (name, share)).ok_or(Unreadable::Shape)).collect()
}

/// One row for each text that was asked about.
pub fn vectors(answer: &[u8]) -> Result<Vec<[f32; DIM]>, Unreadable> {
    let Value::Object(fields) = json(answer)? else {
        return Err(Unreadable::Shape);
    };
    let text = fields.get("vectors").ok_or(Unreadable::Missing)?.as_str().ok_or(Unreadable::Shape)?;
    let bytes = b64decode(text)?;
    let (rows, rest) = bytes.as_chunks::<{ DIM * 4 }>();
    if !rest.is_empty() {
        return Err(Unreadable::Answer);
    }
    Ok(rows
        .iter()
        .map(|bytes| {
            let mut row = [0.0; DIM];
            for (to, four) in row.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *to = f32::from_le_bytes(*four);
            }
            row
        })
        .collect())
}

/// `base64.b64decode` without `validate`: what is not of the alphabet is passed over, and so is padding wherever it stands; at the
/// end the last four letters must be whole, counting the `=` that follow the last letter.
fn b64decode(text: &str) -> Result<Vec<u8>, Unreadable> {
    if !text.is_ascii() {
        return Err(Unreadable::Answer);
    }
    let mut letters = Vec::with_capacity(text.len());
    let mut pads = 0_usize;
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/' {
            letters.push(byte);
            pads = 0;
        } else if byte == b'=' {
            pads = pads.saturating_add(1);
        }
    }
    let left = letters.len() % 4;
    if left == 1 || (left > 1 && left.saturating_add(pads) < 4) {
        return Err(Unreadable::Answer);
    }
    let config = GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(DecodePaddingMode::RequireNone);
    GeneralPurpose::new(&base64::alphabet::STANDARD, config).decode(letters).map_err(|_why| Unreadable::Answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What CPython 3.14 makes of each.
    #[test]
    fn padding_is_read_as_python_reads_it() {
        for (text, bytes) in [("QU==JD", &b"ABC"[..]), ("QQ=x=", b"A\x0c"), ("=QUJD====", b"ABC"), ("QU JD!", b"ABC")] {
            assert_eq!(b64decode(text).as_deref(), Ok(bytes), "{text}");
        }
        for text in ["QQ=", "QQ==QUJD", "Q=Q=", "QUJDQ", "é"] {
            assert_eq!(b64decode(text), Err(Unreadable::Answer), "{text}");
        }
    }
}
