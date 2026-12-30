//! Stage measurements after inference: float32 envelopes and the 50 Hz beat tracker’s decisions.

mod envelopes;
mod sections;

pub use envelopes::{energy, fold};
pub use sections::sections;

use crate::align;
use crate::py::num;
use crate::series::{self, Fault};

/// The percentile position is computed in double precision, but NumPy interpolates the two samples in float32.
pub fn level(mut samples: Vec<f32>) -> Result<Vec<f32>, Fault> {
    let last = samples.len().checked_sub(1).ok_or(Fault::Index)?;
    if samples.iter().any(|v| v.is_nan()) {
        samples.fill(f32::NAN);
        return Ok(samples);
    }
    let position = last as f64 * 0.98;
    let at = usize::try_from(num::trunc(position).map_err(|_| Fault::Overflow)?).map_err(|_| Fault::Overflow)?;
    let mut sorted = samples.clone();
    let (_, low, upper) = sorted.select_nth_unstable_by(at, f32::total_cmp);
    let a = *low;
    let b = upper.iter().copied().min_by(f32::total_cmp).unwrap_or(a);
    let t = position.fract();
    let scale = if t < 0.5 { a + (b - a) * num::to_f32(t) } else { b - (b - a) * num::to_f32(1.0 - t) } + 1e-9;
    for value in &mut samples {
        *value = (*value / scale).clamp(0.0, 1.5);
    }
    Ok(samples)
}

#[derive(Debug, PartialEq)]
pub enum LoudnessError<E> {
    Input(Fault),
    Kernel(E),
}

/// A partial window at the end contributes nothing, including when there is no whole window.
/// The caller supplies its vector square root: Torch's CPU kernel can differ from scalar sqrt by one ULP.
pub fn loudness<E>(wave: &[f32], hop: usize, roots: impl FnOnce(&mut [f32]) -> Result<(), E>) -> Result<Vec<f32>, LoudnessError<E>> {
    let count = wave.len().checked_div(hop).ok_or(LoudnessError::Input(Fault::ZeroDivision))?;
    if count == 0 {
        return Err(LoudnessError::Input(Fault::Index));
    }
    let mut energy = Vec::with_capacity(count);
    let mut squares = Vec::with_capacity(hop);
    for window in wave.chunks_exact(hop) {
        squares.clear();
        squares.extend(window.iter().map(|v| v * v));
        energy.push(align::mean(&squares));
    }
    roots(&mut energy).map_err(LoudnessError::Kernel)?;
    level(energy).map_err(LoudnessError::Input)
}

fn peaks(scores: &[f32]) -> Vec<f64> {
    let mut result: Vec<f64> = Vec::new();
    let mut count = 0.0;
    for (i, &value) in scores.iter().enumerate() {
        if value <= 0.0 || value.is_nan() {
            continue;
        }
        let window = i.saturating_sub(3)..i.saturating_add(4).min(scores.len());
        if scores.get(window).is_some_and(|part| part.iter().any(|&s| s > value || s.is_nan())) {
            continue;
        }
        let frame = i as f64;
        if let Some(last) = result.last_mut()
            && frame - *last <= 1.0
        {
            count += 1.0;
            *last += (frame - *last) / count;
        } else {
            count = 1.0;
            result.push(frame);
        }
    }
    for t in &mut result {
        *t /= 50.0;
    }
    result
}

/// Complete gaps of two to four periods and attach each downbeat before rounding times for the stage.
pub fn pulse(beat: &[f32], downbeat: &[f32]) -> Result<(Vec<f64>, Vec<usize>), Fault> {
    if beat.len() != downbeat.len() || beat.is_empty() {
        return Err(Fault::Value);
    }
    let times = peaks(beat);
    if times.len() < 4 {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut periods: Vec<_> = times.array_windows().map(|[a, b]| b - a).collect();
    let period = series::median(&mut periods);
    let mut full = Vec::with_capacity(times.len());
    let mut bars = Vec::new();
    let mut downbeats = peaks(downbeat).into_iter().peekable();
    let mut previous: Option<f64> = None;
    let mut beats = times.into_iter().peekable();
    while let Some(t) = beats.next() {
        if let Some(last) = previous {
            let gap: f64 = t - last;
            let n = num::round_half_even(gap / period);
            if (2..=4).contains(&n) && (gap / n as f64 - period).abs() < 0.12 * period {
                // Interpolated beats stay NumPy scalars; only the original peaks are cast to Python floats.
                full.extend((1..n).map(|k| num::round_numpy(last + gap / n as f64 * k as f64, 3)));
            }
        }
        // Attach to original peaks only. Duplicates collapse and an exact tie goes to the earlier peak.
        while downbeats.next_if(|&d| beats.peek().is_none_or(|next| (d - t).abs() <= (d - next).abs())).is_some() {
            if bars.last() != Some(&full.len()) {
                bars.push(full.len());
            }
        }
        full.push(num::round_to(t, 3).map_err(|_| Fault::Overflow)?);
        previous = Some(t);
    }
    Ok((full, bars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_windows_affect_the_reference_level() {
        let roots = |values: &mut [f32]| {
            for v in values {
                *v = v.sqrt();
            }
            Ok::<_, ()>(())
        };
        assert_eq!(loudness(&[1., -1., -1., 1., 50.], 2, roots), Ok(vec![1., 1.]));
        assert_eq!(loudness(&[1.], 2, roots), Err(LoudnessError::Input(Fault::Index)));
        assert_eq!(loudness(&[1.], 0, roots), Err(LoudnessError::Input(Fault::ZeroDivision)));
        assert_eq!(loudness(&[1.], 1, |_| Err("kernel")), Err(LoudnessError::Kernel("kernel")));
        assert_eq!(level(vec![0., 0., 0.]), Ok(vec![0., 0., 0.]));
    }

    #[test]
    fn a_plateau_uses_the_running_centre_not_the_last_sample() {
        assert_eq!(peaks(&[1., 1., 1., 0., -1., 0., 0., 2.]), [0.01, 0.04, 0.14]);
    }

    #[test]
    fn interpolated_beats_round_like_numpy_scalars() {
        let mut beats = [0.0; 96];
        for i in [62, 66, 70, 71, 87, 91, 95] {
            beats[i] = 1.0;
        }
        assert_eq!(pulse(&beats, &[0.; 96]), Ok((vec![1.24, 1.32, 1.41, 1.492, 1.575, 1.658, 1.74, 1.82, 1.9], vec![])));
    }

    #[test]
    fn a_downbeat_does_not_snap_to_an_invented_beat() {
        let mut beats = [0.0; 101];
        for i in [0, 25, 75, 100] {
            beats[i] = 1.0;
        }
        let mut bars = [0.0; 101];
        bars[50] = 1.0;
        bars[40] = 1.0;
        assert_eq!(pulse(&beats, &bars), Ok((vec![0., 0.5, 1., 1.5, 2.], vec![1])));
    }
}
