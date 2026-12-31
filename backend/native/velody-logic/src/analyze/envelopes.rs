//! The `fold` that projects a spectrogram onto chroma and log bands, and the
//! `wide` smoothing behind `env["energy"]` (`backend/stage/analyze.py`).

use crate::py::num;
use crate::series::{self, Fault};

/// Frequency bins of the 44.1 kHz, FFT-2048 spectrogram: `2048 / 2 + 1`.
const BINS: usize = 1025;
/// Twelve chroma rows and sixteen band rows (`bands == 1..16`).
const ROWS: usize = 28;
/// The smoothing kernel is `FPS * 3` taps long (`FPS = 30`).
const KERNEL_LEN: usize = 90;

/// Row-major `28 x 1025` float32 weights: twelve chroma rows, then bands 1 to
/// 16 over `np.geomspace(60, 14000, 17)`. Each row is divided by its count of
/// one-bins, floored at one, as `fold /= np.maximum(fold.sum(1, keepdims=True), 1)`.
/// `np.round` is ties-even and `np.digitize(..., right=False)` counts every
/// edge at or below the bin frequency.
pub fn fold() -> Vec<f32> {
    let edges: [f64; 17] = std::array::from_fn(|i| 60.0 * (14000.0_f64 / 60.0).powf(i as f64 / 16.0));
    let mut out = vec![0.0_f32; ROWS * BINS];
    let mut mark = |row: usize, bin: usize| {
        if let Some(cell) = out.get_mut(row.saturating_mul(BINS).saturating_add(bin)) {
            *cell = 1.0;
        }
    };
    for i in 0..BINS {
        let hz = i as f64 * (22050.0 / 1024.0);
        if hz > 80.0 && hz < 4000.0 {
            let chroma = num::round_half_even(12.0 * (hz / 440.0).log2()).rem_euclid(12);
            if let Ok(row) = usize::try_from(chroma) {
                mark(row, i);
            }
        }
        let band = edges.partition_point(|&edge| edge <= hz);
        if (1..=16).contains(&band) {
            mark(band.saturating_add(11), i);
        }
    }
    for row in out.as_chunks_mut::<BINS>().0 {
        let count = row.iter().sum::<f32>().max(1.0);
        row.iter_mut().for_each(|weight| *weight /= count);
    }
    out
}

/// `np.convolve(rms, wide, "same") / (np.convolve(ones, wide, "same") + 1e-9)`
/// with `wide = np.ones(FPS * 3) / (FPS * 3)`, in float64. The result keeps
/// the full `"same"` width, `max(90, rms.len())`; the caller truncates.
pub fn energy(rms: &[f32]) -> Result<Vec<f64>, Fault> {
    let wide = [1.0_f64 / KERNEL_LEN as f64; KERNEL_LEN];
    let mut signal: Vec<_> = rms.iter().copied().map(f64::from).collect();
    let mut smoothed = series::convolve_same(&signal, &wide)?;
    signal.fill(1.0);
    for (out, weight) in smoothed.iter_mut().zip(series::convolve_same(&signal, &wide)?) {
        *out /= weight + 1e-9;
    }
    Ok(smoothed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(fold: &[f32], row: usize, bin: usize) -> f32 {
        fold.get(row.saturating_mul(BINS).saturating_add(bin)).copied().unwrap_or(f32::NAN)
    }

    fn assert_close(got: f64, want: f64, tol: f64) {
        assert!((got - want).abs() <= tol, "got {got}, want {want} within {tol}");
    }

    #[test]
    fn fold_shape_and_edge_bins() {
        let fold = fold();
        assert_eq!(fold.len(), ROWS.saturating_mul(BINS));
        // 0 Hz is below every band edge and outside the chroma range.
        for row in 0..ROWS {
            assert_eq!(at(&fold, row, 0), 0.0);
        }
        // 64.45 Hz is the only bin in [60, 84.36): band 1 alone, with weight 1.
        for row in 0..ROWS {
            assert_eq!(at(&fold, row, 3), if row == 12 { 1.0 } else { 0.0 });
        }
        // 86.13 Hz is band 2 and -28.25 semitones from A440, rounding to 8.
        assert!(at(&fold, 8, 4) > 0.0);
        assert!(at(&fold, 13, 4) > 0.0);
        assert_eq!(at(&fold, 0, 4), 0.0);
        assert_eq!(at(&fold, 12, 4), 0.0);
    }

    #[test]
    fn fold_known_frequencies_and_top_band() {
        let fold = fold();
        // 430.66 Hz is -0.37 semitones from A440 (chroma 0) and in band 6.
        assert!(at(&fold, 0, 20) > 0.0);
        assert_eq!(at(&fold, 1, 20), 0.0);
        assert!(at(&fold, 17, 20) > 0.0);
        // 258.40 Hz is -9.22 semitones from A440, so C: -9 mod 12 = 3.
        assert!(at(&fold, 3, 12) > 0.0);
        assert_eq!(at(&fold, 2, 12), 0.0);
        assert_eq!(at(&fold, 4, 12), 0.0);
        // 4005.17 Hz is past the chroma ceiling but in band 13.
        for row in 0..12 {
            assert_eq!(at(&fold, row, 186), 0.0);
        }
        assert!(at(&fold, 24, 186) > 0.0);
        // Band 16 holds bins 463..=650, so its weight is exactly 1/188.
        assert_eq!(at(&fold, 27, 463), 1.0_f32 / 188.0);
        assert_eq!(at(&fold, 27, 462), 0.0);
        assert!(at(&fold, 26, 462) > 0.0);
    }

    #[test]
    fn energy_constant_input_keeps_its_level_at_the_kernel_boundaries() {
        for len in [1usize, 89, 90, 91] {
            let got = energy(&vec![0.5_f32; len]).unwrap();
            assert_eq!(got.len(), len.max(KERNEL_LEN), "input length {len}");
            let overlap = len.min(KERNEL_LEN);
            let weight = overlap as f64 / KERNEL_LEN as f64;
            assert_close(got[got.len() >> 1], 0.5 * weight / (weight + 1e-9), 1e-12);
            let start = overlap.div_ceil(2) as f64 / KERNEL_LEN as f64;
            assert_close(got[0], 0.5 * start / (start + 1e-9), 1e-12);
        }
        assert_eq!(energy(&[]), Err(Fault::Value));
    }

    #[test]
    fn energy_impulse_lands_in_the_centred_window() {
        let mut rms = [0.0_f32; 91];
        rms[0] = 90.0;
        let got = energy(&rms).unwrap();
        for (i, value) in got.into_iter().enumerate() {
            let expected = if i <= 45 { 1.0 / ((45.0 + i as f64) / 90.0 + 1e-9) } else { 0.0 };
            assert_close(value, expected, 1e-11);
        }
    }
}
