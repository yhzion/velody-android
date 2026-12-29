//! faster-whisper's `FeatureExtractor` (the log-mel bands the model hears), with the arithmetic of the NumPy it runs on: the
//! transform of pocketfft, the magnitude and the base-10 logarithm of NumPy's AVX-512 loops, and the matrix product of its
//! OpenBLAS.

use std::f64::consts::PI;
use velody_logic::py::num::to_f32;
use velody_logic::spectrum::{log10, magnitude};

use crate::fft::{LENGTH, RealFft};

pub const RATE: usize = 16_000;
/// Samples from one frame to the next: 10 ms.
pub const HOP: usize = 160;
/// The frames of one window of the model: 30 s.
pub const WINDOW: usize = 3000;
const BINS: usize = LENGTH.div_euclid(2) + 1;

/// `matrix product of bands x bins and bins x frames` in float32: `filters` row by row, `power` frame by frame (each frame its
/// 201 bins together), the answer band by band.
pub trait Product {
    /// # Errors
    /// The matrices do not have the declared dimensions.
    fn product(&self, bands: usize, frames: usize, filters: &[f32], power: &[f32], into: &mut [f32]) -> Result<(), String>;
}

/// The log-mel bands of a recording: `bands` rows of `frames` numbers.
pub struct Mel {
    pub values: Vec<f32>,
    pub bands: usize,
    pub frames: usize,
}

impl Mel {
    /// `pad_or_trim(features[:, from:from + count])`: the window the model hears, its rows one after another.
    ///
    /// # Errors
    /// The values do not have the declared shape.
    pub fn window(&self, from: usize, count: usize) -> Result<Vec<f32>, String> {
        let wrong = "invalid mel window dimensions";
        if self.bands.checked_mul(self.frames) != Some(self.values.len()) {
            return Err(wrong.to_owned());
        }
        let mut out = vec![0.0; self.bands.checked_mul(WINDOW).ok_or(wrong)?];
        if from < self.frames {
            let end = from.saturating_add(count.min(WINDOW)).min(self.frames);
            for (input, output) in self.values.chunks_exact(self.frames).zip(out.as_chunks_mut::<WINDOW>().0) {
                let row = input.get(from..end).ok_or(wrong)?;
                output.get_mut(..row.len()).ok_or(wrong)?.copy_from_slice(row);
            }
        }
        Ok(out)
    }
}

pub struct Extractor {
    bands: usize,
    window: [f32; LENGTH],
    filters: Vec<f32>,
    fft: RealFft,
}

impl Extractor {
    #[must_use]
    pub fn new(bands: usize) -> Self {
        let mut window = [0.0; LENGTH];
        for (at, value) in window.iter_mut().enumerate() {
            // `np.hanning(401)[:-1]`.
            let n = 2.0 * at as f64 - LENGTH as f64;
            *value = to_f32(0.5 + 0.5 * (PI * n / LENGTH as f64).cos());
        }
        Self { bands, window, filters: filters(bands), fft: RealFft::default() }
    }

    /// The bands of `samples` with 160 samples of silence behind them.
    ///
    /// # Errors
    /// The transform or matrix product cannot be computed with these dimensions.
    pub fn features(&self, samples: &[f32], product: &dyn Product) -> Result<Mel, String> {
        let wrong = "invalid spectrogram dimensions";
        let length = samples.len().checked_add(HOP).ok_or(wrong)?;
        // The frames lie 160 apart over the samples mirrored by 200 at both ends; the last frame is left out.
        let frames = length.div_euclid(HOP);
        let half = LENGTH.div_euclid(2);
        let at = |place: usize| {
            let inside = if place < half {
                half.saturating_sub(place)
            } else if place < half.saturating_add(length) {
                place.saturating_sub(half)
            } else {
                length.saturating_mul(2).saturating_add(half).saturating_sub(place.saturating_add(2))
            };
            samples.get(inside).copied().unwrap_or(0.0)
        };
        let mut power = vec![0.0_f32; frames.checked_mul(BINS).ok_or(wrong)?];
        let (mut frame, mut work) = ([0.0_f64; LENGTH], [0.0_f64; LENGTH]);
        for (start, out) in (0..length).step_by(HOP).zip(power.as_chunks_mut::<BINS>().0) {
            for (place, (value, weight)) in frame.iter_mut().zip(&self.window).enumerate() {
                // Windowed in float32, transformed in float64.
                *value = f64::from(at(start.saturating_add(place)) * weight);
            }
            self.fft.run(&mut frame, &mut work)?;
            let [dc, pairs @ .., nyquist] = &frame;
            out[0] = square(magnitude(to_f32(*dc), 0.0));
            for (bin, &[re, im]) in out.iter_mut().skip(1).zip(pairs.as_chunks::<2>().0) {
                *bin = square(magnitude(to_f32(re), to_f32(im)));
            }
            out[BINS - 1] = square(magnitude(to_f32(*nyquist), 0.0));
        }
        let mut values = vec![0.0_f32; self.bands.checked_mul(frames).ok_or(wrong)?];
        product.product(self.bands, frames, &self.filters, &power, &mut values)?;
        let mut most = f32::NEG_INFINITY;
        for value in &mut values {
            *value = log10(value.max(1e-10)).ok_or("invalid logarithm table index")?;
            most = most.max(*value);
        }
        let floor = most - 8.0;
        for value in &mut values {
            *value = (value.max(floor) + 4.0) / 4.0;
        }
        Ok(Mel { values, bands: self.bands, frames })
    }
}

fn square(x: f32) -> f32 {
    x * x
}

/// `get_mel_filters`: Slaney's triangles over the 201 bins, reckoned in float64 and kept in float32.
fn filters(bands: usize) -> Vec<f32> {
    const STEP: f64 = 200.0 / 3.0;
    let bend = 1000.0 / STEP;
    let log_step = 6.4_f64.ln() / 27.0;
    let highest = 45.245_640_471_924_965_f64;
    let last = bands.saturating_add(1);
    let edges: Vec<f64> = (0..=last)
        .map(|at| {
            let mel = if at == last { highest } else { at as f64 * (highest / last as f64) };
            if mel >= bend { 1000.0 * (log_step * (mel - bend)).exp() } else { STEP * mel }
        })
        .collect();
    let spacing = 1.0 / (LENGTH as f64 * (1.0 / RATE as f64));
    let mut out = Vec::with_capacity(bands.saturating_mul(BINS));
    for &[low, middle, high] in edges.array_windows::<3>() {
        let norm = 2.0 / (high - low);
        for bin in 0..BINS {
            let frequency = bin as f64 * spacing;
            let rising = -(low - frequency) / (middle - low);
            let falling = (high - frequency) / (high - middle);
            out.push(to_f32(rising.min(falling).max(0.0) * norm));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logarithm_and_magnitude_are_those_of_numpy() {
        // Read off `np.log10` and `np.abs` of float32 values with NumPy 2.5.5 on an AVX-512 processor.
        for (x, y) in LOGS {
            assert_eq!(log10(f32::from_bits(x)).unwrap().to_bits(), y, "log10 of {}", f32::from_bits(x));
        }
        for (re, im, whole) in MAGNITUDES {
            assert_eq!(magnitude(f32::from_bits(re), f32::from_bits(im)).to_bits(), whole);
        }
    }

    include!("mel_numbers.rs");
}
