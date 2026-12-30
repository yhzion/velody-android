//! The sound as the phone sends and gets it: 16-bit samples, and whole frames of them (`backend/audio.py`).

use crate::py::{
    num,
    raised::{Raised, Result},
};
use crate::voice_gateway::sound::FRAME_SAMPLES;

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

/// Collects audio and hands it out in whole frames.
#[derive(Debug)]
pub struct Frames {
    size: usize,
    pending: Vec<f32>,
}

impl Frames {
    pub fn new(size: usize) -> Self {
        Self { size: size.max(1), pending: Vec::new() }
    }

    /// The frames that are whole now, as the caller keeps them.
    pub fn push<F: for<'a> From<&'a [f32]>>(&mut self, audio: &[f32]) -> Vec<F> {
        self.pending.extend_from_slice(audio);
        let whole = self.pending.len().checked_div(self.size).unwrap_or(0).saturating_mul(self.size);
        let frames = self.pending.get(..whole).unwrap_or_default().chunks_exact(self.size).map(F::from).collect();
        self.pending.drain(..whole);
        frames
    }
}

/// Of the phone's frames, as `FrameAssembler()`.
impl Default for Frames {
    fn default() -> Self {
        Self::new(FRAME_SAMPLES)
    }
}

#[cfg(test)]
mod tests {
    use super::{Frames, pcm16_to_f32};

    /// Python answers these with arrays of numpy, which no case can hold.
    #[test]
    fn audio_comes_in_whole_frames() {
        let mut frames = Frames::new(3);
        assert!(frames.push::<Vec<f32>>(&[0.1, 0.2]).is_empty());
        assert_eq!(frames.push::<Vec<f32>>(&[0.3, 0.4, 0.5, 0.6, 0.7]), [vec![0.1, 0.2, 0.3], vec![0.4, 0.5, 0.6]]);
        assert_eq!(frames.pending, [0.7]);
        assert_eq!(pcm16_to_f32(&[0, 0x80, 0, 0x40]).ok(), Some(vec![-1.0, 0.5]));
        assert!(pcm16_to_f32(&[0]).is_err());
    }
}
