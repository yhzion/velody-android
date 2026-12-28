//! What is said to the Haru realtime endpoint and how its words are read, from `backend/haru_realtime.py`.

use crate::py::{
    num,
    raised::{Raised, Result},
    text, value,
};
use crate::voice_gateway::sound::FRAME_SAMPLES;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const SAMPLE_RATE: u32 = 24_000;
const CARD_FIELDS: [&str; 7] = ["persona", "name", "gender", "backchannel", "other_name", "relationship", "situation"];

/// The words around the fields of a character card.
#[derive(Deserialize)]
pub struct Template {
    pub lead: String,
    pub headers: BTreeMap<String, String>,
    pub gender: BTreeMap<String, String>,
    pub backchannel: BTreeMap<String, String>,
}

impl Template {
    pub fn korean() -> Self {
        let map = |of: &[(&str, &str)]| of.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        Self {
            lead: "당신은 아래에 설명된 인물이며, 상대방과 음성으로 대화합니다.".to_owned(),
            headers: map(&[
                ("persona", "[당신의 인물 설정]"),
                ("name", "[당신의 이름]"),
                ("gender", "[당신의 성별]"),
                ("backchannel", "[당신의 맞장구]"),
                ("other_name", "[상대방의 이름]"),
                ("relationship", "[관계]"),
                ("situation", "[상황]"),
            ]),
            gender: map(&[("female", "여성"), ("male", "남성")]),
            backchannel: map(&[("low", "적음"), ("mid", "보통"), ("high", "많음")]),
        }
    }
}

/// Character card text in Haru's own layout.
pub fn render_card(card: &Map<String, Value>, template: &Template) -> Result<String> {
    let mut lines = vec![template.lead.clone()];
    for key in CARD_FIELDS {
        let said = value::said(card, key);
        let mut said = text::strip(&said);
        let words = match key {
            "gender" => Some(&template.gender),
            "backchannel" => Some(&template.backchannel),
            _ => None,
        };
        if let Some(words) = words {
            said = words.get(said).map_or("", String::as_str);
        }
        if !said.is_empty() {
            lines.push(template.headers.get(key).ok_or(Raised::Python("KeyError"))?.clone());
            lines.push(said.to_owned());
        }
    }
    Ok(lines.join("\n"))
}

/// Audio between -1 and 1 as 16-bit samples, cut off beyond.
pub fn f32_to_pcm16(audio: &[f32]) -> Vec<u8> {
    let sample = |x: &f32| num::trunc(f64::from(x.clamp(-1.0, 1.0) * 32767.0)).ok().and_then(|n| i16::try_from(n).ok()).unwrap_or(0);
    audio.iter().flat_map(|x| sample(x).to_le_bytes()).collect()
}

pub fn pcm16_to_f32(data: &[u8]) -> Result<Vec<f32>> {
    let (samples, rest) = data.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(Raised::Python("ValueError"));
    }
    Ok(samples.iter().map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0).collect())
}

/// A mono 16-bit WAV file as an address that holds it.
pub fn wav_data_uri(audio: &[f32]) -> Result<String> {
    let data = f32_to_pcm16(audio);
    let length = u32::try_from(data.len()).ok().filter(|n| *n <= u32::MAX - 36).ok_or(Raised::Python("OverflowError"))?;
    let mut wav = Vec::with_capacity(data.len().saturating_add(44));
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&length.saturating_add(36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    // 16 bytes of format: PCM, one channel, two bytes a sample
    for part in [16, 0x0001_0001, SAMPLE_RATE, SAMPLE_RATE.saturating_mul(2), 0x0010_0002] {
        wav.extend_from_slice(&part.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&length.to_le_bytes());
    wav.extend_from_slice(&data);
    Ok(format!("data:audio/wav;base64,{}", STANDARD.encode(wav)))
}

/// Collects audio and hands it out in whole model frames.
#[derive(Debug)]
pub struct Frames {
    size: usize,
    pending: Vec<f32>,
}

impl Frames {
    pub fn new(size: usize) -> Self {
        Self { size: size.max(1), pending: Vec::new() }
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    pub fn push(&mut self, audio: &[f32]) -> Vec<Vec<f32>> {
        self.push_as(audio)
    }

    /// [`Self::push`] with the frames as the caller keeps them.
    pub fn push_as<F: for<'a> From<&'a [f32]>>(&mut self, audio: &[f32]) -> Vec<F> {
        self.pending.extend_from_slice(audio);
        let whole = self.pending.len().checked_div(self.size).unwrap_or(0).saturating_mul(self.size);
        let frames = self.pending.get(..whole).unwrap_or_default().chunks_exact(self.size).map(F::from).collect();
        self.pending.drain(..whole);
        frames
    }
}

/// Of model frames, as `FrameAssembler()`.
impl Default for Frames {
    fn default() -> Self {
        Self::new(FRAME_SAMPLES)
    }
}

pub fn error_message(event: &Map<String, Value>) -> String {
    let error = event.get("error").filter(|error| value::truthy(error));
    match event.get("error") {
        Some(Value::Object(error)) => ["message", "code"]
            .iter()
            .find_map(|key| error.get(*key).filter(|v| value::truthy(v)))
            .map_or_else(|| value::repr(&Value::Object(error.clone())), value::str),
        _ => value::str(error.unwrap_or(&Value::Object(event.clone()))),
    }
}

pub fn error_code(event: &Map<String, Value>) -> String {
    let code = event.get("error").and_then(|error| error.get("code")).filter(|code| value::truthy(code));
    code.map_or_else(|| "haru_error".to_owned(), value::str)
}

#[cfg(test)]
mod tests {
    use super::{Frames, pcm16_to_f32};

    /// Python answers these with arrays of numpy, which no case can hold.
    #[test]
    fn audio_comes_in_whole_frames() {
        let mut frames = Frames::new(3);
        assert!(frames.push(&[0.1, 0.2]).is_empty());
        assert_eq!(frames.push(&[0.3, 0.4, 0.5, 0.6, 0.7]), [vec![0.1, 0.2, 0.3], vec![0.4, 0.5, 0.6]]);
        assert_eq!(frames.pending(), 1);
        assert_eq!(pcm16_to_f32(&[0, 0x80, 0, 0x40]).ok(), Some(vec![-1.0, 0.5]));
        assert!(pcm16_to_f32(&[0]).is_err());
    }
}
