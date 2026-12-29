//! `palate.bank`, `spectrogram` and `patches`: what all of these networks look at, one row every 16 ms.

use super::reckon::{BINS, FFT, Rfft};
use velody_logic::spectrum::{log10, magnitude};

pub(crate) const RATE: u16 = 16000;
const HOP: usize = 256;
pub(crate) const BANDS: usize = 96;
/// Rows that the small networks see of a second of sound: `RATE / HOP`.
pub(crate) const FPS: f64 = 62.5;
/// The rows from one look to the next.
pub(crate) const PATCH: usize = 128;

/// One of Slaney's mel filters: its weights from `first` on; elsewhere it hears nothing.
struct Band {
    first: usize,
    weights: Vec<f32>,
}

pub(crate) struct Spectrum {
    window: Vec<f32>,
    bank: Vec<Band>,
    fft: Rfft,
}

/// `numpy.linspace(from, to, count)`.
fn spaced(from: f64, to: f64, count: u32) -> impl Iterator<Item = f64> {
    let last = count.saturating_sub(1);
    let step = (to - from) / f64::from(last);
    (0..count).map(move |at| if at == last { to } else { f64::from(at) * step + from })
}

fn hz(mel: f64) -> f64 {
    if mel < 15.0 { 200.0 * mel / 3.0 } else { 1000.0 * ((mel - 15.0) * 6.4_f64.ln() / 27.0).exp() }
}

/// Slaney's mel filters, each of the same area.
fn bank() -> Vec<Band> {
    let top = 15.0 + 27.0 * 8.0_f64.ln() / 6.4_f64.ln();
    let edges: Vec<f64> = spaced(0.0, top, 98).map(hz).collect();
    let bins: Vec<f64> = spaced(0.0, f64::from(RATE) / 2.0, 257).collect();
    edges
        .windows(3)
        .map(|edge| {
            let [low, middle, high] = [edge.first(), edge.get(1), edge.get(2)].map(|one| one.copied().unwrap_or_default());
            #[expect(clippy::cast_possible_truncation, reason = "`astype(numpy.float32)`")]
            let heard =
                |bin: f64| (((bin - low) / (middle - low)).min((high - bin) / (high - middle)).max(0.0) * 2.0 / (high - low)) as f32;
            let first = bins.iter().position(|&bin| heard(bin) > 0.0).unwrap_or(0);
            let weights = bins.iter().skip(first).map(|&bin| heard(bin)).take_while(|&weight| weight > 0.0).collect();
            Band { first, weights }
        })
        .collect()
}

impl Spectrum {
    pub(crate) fn new() -> Result<Self, &'static str> {
        // `numpy.hanning(513)[:-1].astype(numpy.float32)`
        #[expect(clippy::cast_possible_truncation, reason = "`astype(numpy.float32)`")]
        let window = (0..512_u32).map(|at| (0.5 + 0.5 * (std::f64::consts::PI * (2.0 * f64::from(at) - 512.0) / 512.0).cos()) as f32);
        Ok(Self { window: window.collect(), bank: bank(), fft: Rfft::new().ok_or("invalid FFT rotations")? })
    }

    /// The rows of a recording, `BANDS` numbers each, one after the other.
    pub(crate) fn rows(&self, sound: &[f32]) -> Result<Vec<f32>, &'static str> {
        // `numpy.pad(sound, 256)`: half a window of silence before and after.
        let mut padded = vec![0.0; sound.len().saturating_add(FFT)];
        if let Some(middle) = padded.get_mut(HOP..HOP.saturating_add(sound.len())) {
            middle.copy_from_slice(sound);
        }
        let count = sound.len().div_euclid(HOP).saturating_add(1);
        let mut rows = Vec::with_capacity(count.saturating_mul(BANDS));
        let (mut frame, mut scratch, mut bins) = ([0.0; FFT], [0.0; FFT], [(0.0, 0.0); BINS]);
        let mut power = [0.0_f32; BINS];
        for start in (0..count).map(|row| row.saturating_mul(HOP)) {
            let looked = padded.get(start..start.saturating_add(FFT)).unwrap_or_default();
            for ((into, &sample), &weight) in frame.iter_mut().zip(looked).zip(&self.window) {
                // NumPy multiplies in float32 before widening the window for the transform.
                *into = f64::from(sample * weight);
            }
            self.fft.run(&mut frame, &mut scratch, &mut bins).ok_or("invalid FFT dimensions")?;
            for (into, &(re, im)) in power.iter_mut().zip(&bins) {
                let size = magnitude(re, im);
                *into = size * size;
            }
            for band in &self.bank {
                // As OpenBLAS adds up a row: one bin after the other, rounded once each.
                let heard = power.iter().skip(band.first).zip(&band.weights).fold(0.0, |all, (power, weight)| power.mul_add(*weight, all));
                rows.push(log10(1.0 + 1e4 * heard).ok_or("invalid logarithm table index")?);
            }
        }
        Ok(rows)
    }
}

/// One look every `PATCH` rows; the last ones, which reach over the end, look at what is before it. The looks and how
/// many they are, one after the other.
pub(crate) fn patches(rows: &[f32], size: usize) -> (Vec<f32>, usize) {
    let had = rows.as_chunks::<BANDS>().0.len();
    let last = had.saturating_sub(size);
    let height = had.max(size);
    let count = height.saturating_sub(PATCH).saturating_add(1).max(1).div_ceil(PATCH);
    let wide = size.saturating_mul(BANDS);
    let mut looks = Vec::with_capacity(count.saturating_mul(wide));
    for at in (0..count).map(|one| one.saturating_mul(PATCH).min(last)) {
        let end = looks.len().saturating_add(wide);
        let from = at.saturating_mul(BANDS);
        looks.extend_from_slice(rows.get(from..from.saturating_add(wide).min(rows.len())).unwrap_or_default());
        // A recording shorter than one look is followed by nothing.
        looks.resize(end, 0.0);
    }
    (looks, count)
}

#[cfg(test)]
mod tests {
    use super::{BANDS, RATE, Spectrum, patches};

    fn loudest(spectrum: &Spectrum, height: f32) -> usize {
        let sound: Vec<f32> = (0..RATE).map(|at| (2.0 * std::f32::consts::PI * height * f32::from(at) / f32::from(RATE)).sin()).collect();
        let rows = spectrum.rows(&sound).unwrap();
        let mut all = [0.0_f32; BANDS];
        let (frames, tail) = rows.as_chunks::<BANDS>();
        assert!(tail.is_empty());
        for row in frames.iter().skip(10).take(frames.len().saturating_sub(20)) {
            all.iter_mut().zip(row).for_each(|(all, one)| *all += one);
        }
        all.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0
    }

    #[test]
    fn a_tone_stands_in_the_band_of_its_height() {
        let spectrum = Spectrum::new().unwrap();
        assert_eq!((loudest(&spectrum, 440.0), loudest(&spectrum, 4000.0)), (13, 74));
    }

    #[test]
    fn looks_never_reach_over_the_end() {
        let rows: Vec<f32> = (0..400_u16 * 96).map(f32::from).collect();
        let (looks, count) = patches(&rows, 187);
        assert_eq!((count, looks.len()), (3, 3 * 187 * 96));
        assert_eq!(looks.get(looks.len() - 96..), rows.get(rows.len() - 96..));
        let (short, count) = patches(&rows[..50 * 96], 128);
        assert_eq!((count, short.len()), (1, 128 * 96));
        assert_eq!(short.get(50 * 96..), Some(&vec![0.0; 78 * 96][..]));
    }
}
