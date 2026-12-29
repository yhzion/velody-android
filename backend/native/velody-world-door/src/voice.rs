//! O8: `velody_out::voice`, asked as `slices/voice.py` asks the Python. Sound goes in and comes out as the hex of its bytes.

use serde_json::{Value, json};
use std::{fmt::Write, time::Duration};
use velody_out::voice::{Voice, VoiceError};

pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    let bytes = pairs.iter().map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok());
    bytes.chain(rest.first().map(|_| None)).collect()
}

/// The bytes of samples, little-endian, as hex.
pub(crate) fn hex_of(samples: &[f32]) -> String {
    let mut text = String::new();
    for byte in samples.iter().flat_map(|sample| sample.to_le_bytes()) {
        if write!(text, "{byte:02x}").is_err() {
            break;
        }
    }
    text
}

fn told(result: Result<Value, VoiceError>) -> Value {
    match result {
        Ok(value) => json!({"got": value}),
        Err(_) => json!({"raises": "failed"}),
    }
}

pub(crate) async fn call(voice: &Voice, name: &str, args: &[Value]) -> Value {
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let wav = || unhex(text(0)?);
    let answer = async {
        Some(match name {
            "voice.stt_transcribe" => told(voice.transcribe(&wav()?).await.map(Value::from)),
            "voice.overhear" => told(voice.overhear(&wav()?, text(1)?).await.map(Value::from)),
            "voice.tts_synthesize" => {
                let said = voice.synthesize(text(0)?);
                let sound = |made: Result<std::sync::Arc<Vec<f32>>, VoiceError>| told(made.map(|sound| hex_of(&sound).into()));
                // The second argument: after so many seconds the caller leaves.
                match args.get(1).and_then(Value::as_f64) {
                    None => sound(said.await),
                    Some(after) => match tokio::time::timeout(Duration::try_from_secs_f64(after).ok()?, said).await {
                        Ok(made) => sound(made),
                        Err(_) => json!({"got": "left"}),
                    },
                }
            }
            _ => return None,
        })
    }
    .await;
    voice.settle().await; // what goes on behind the answer is part of what the call did, as the Python's threads are
    answer.unwrap_or_else(|| json!({"not_asked": name}))
}
