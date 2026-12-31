//! A frame of sound: how loud it is, and as a WAV file.

use crate::py::num;

pub use crate::protocol::SAMPLE_RATE;
/// So many samples are one model frame.
pub const FRAME_SAMPLES: usize = 3200;
/// One model frame of 3200 samples, 133 ms.
pub const FRAME_SECONDS: f64 = 3200.0 / 24_000.0;

fn square(sample: &f32) -> f64 {
    f64::from(*sample) * f64::from(*sample)
}

/// The sum of the squares, added up in the order of `numpy`, so that the last digit is the same: a level is compared with a
/// threshold. In halves, and eight sums side by side.
fn squares(audio: &[f32]) -> f64 {
    if audio.len() < 8 {
        return audio.iter().fold(0.0, |sum, sample| sum + square(sample));
    }
    if audio.len() > 128 {
        let (left, right) = audio.split_at((audio.len() >> 1) & !7);
        return squares(left) + squares(right);
    }
    let (eights, rest) = audio.as_chunks::<8>();
    let mut sums = [0.0; 8];
    for eight in eights {
        for (sum, sample) in sums.iter_mut().zip(eight) {
            *sum += square(sample);
        }
    }
    let [a, b, c, d, e, f, g, h] = sums;
    rest.iter().fold(((a + b) + (c + d)) + ((e + f) + (g + h)), |sum, sample| sum + square(sample))
}

/// The mean of the squares.
pub fn power(audio: &[f32]) -> f64 {
    if audio.is_empty() {
        return 0.0;
    }
    let samples = audio.len() as f64;
    (0.0 + squares(audio)) / samples
}

pub fn rms(audio: &[f32]) -> f64 {
    power(audio).sqrt()
}

/// Why there is no WAV file; `NoRate` in the words of Python's `wave`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavError {
    NoRate,
    TooLong,
}

impl WavError {
    pub fn text(self) -> &'static str {
        match self {
            WavError::NoRate => "sampling rate not specified",
            WavError::TooLong => "too much sound for a WAV header",
        }
    }
}

/// Puts the samples behind `into` as 16-bit little-endian PCM; what is louder than full is cut.
pub fn pcm16(audio: &[f32], into: &mut Vec<u8>) {
    for sample in audio {
        into.extend_from_slice(&num::to_i16(sample.clamp(-1.0, 1.0) * 32767.0).to_le_bytes());
    }
}

/// Mono, 16 bit.
pub fn wav_bytes(audio: &[f32], rate: u32) -> Result<Vec<u8>, WavError> {
    let mut wav = wav_header(audio.len().saturating_mul(2), rate)?;
    pcm16(audio, &mut wav);
    Ok(wav)
}

/// What stands before so many bytes of sound, mono and 16 bit, with room for them.
pub fn wav_header(bytes: usize, rate: u32) -> Result<Vec<u8>, WavError> {
    if rate == 0 {
        return Err(WavError::NoRate);
    }
    let data = u32::try_from(bytes).map_err(|_large| WavError::TooLong)?;
    let riff = data.checked_add(36).ok_or(WavError::TooLong)?;
    let per_second = rate.checked_mul(2).ok_or(WavError::TooLong)?;
    let mut wav = Vec::with_capacity(bytes.saturating_add(44));
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&[1, 0, 1, 0]); // PCM, one channel
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&per_second.to_le_bytes());
    wav.extend_from_slice(&[2, 0, 16, 0]); // two bytes a sample, 16 bits
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    Ok(wav)
}
