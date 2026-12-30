//! Where a recording turns into something else, from the raw 28-row colour
//! matrix before its chroma normalisation.

use crate::py::num;
use crate::series::{self, Fault};
use std::cmp::Ordering;

const FPS: usize = 30;
const ROWS: usize = 28;
const CHROMA_ROWS: usize = 12;
const FEATURES: usize = 30;
const WEIGHTS: [f64; FEATURES] = [
    0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5,
    0.5, 2.5, 2.0,
];

/// Python's `np.arange(0, duration, 2.0)` for a finite duration.
fn arange_two(duration: f64) -> Result<Vec<f64>, Fault> {
    if duration <= 0.0 {
        return Ok(Vec::new());
    }
    let count = usize::try_from(num::trunc((duration / 2.0).ceil()).map_err(|_| Fault::Overflow)?).map_err(|_| Fault::Overflow)?;
    let mut grid = Vec::new();
    grid.try_reserve_exact(count).map_err(|_too_large| Fault::Overflow)?;
    grid.extend((0..count).map(|k| k as f64 * 2.0));
    Ok(grid)
}

/// `np.clip((edge * FPS).astype(int), 0, last)`, truncating toward zero.
fn frame_of(edge: f64, last: usize) -> Result<usize, Fault> {
    let raw = num::trunc(edge * FPS as f64).map_err(|_| Fault::Value)?;
    let last = i128::try_from(last).map_err(|_| Fault::Overflow)?;
    usize::try_from(raw.clamp(0, last)).map_err(|_| Fault::Overflow)
}

fn set_feature(features: &mut [f64; FEATURES], index: usize, value: f64) -> Result<(), Fault> {
    *features.get_mut(index).ok_or(Fault::Index)? = value;
    Ok(())
}

fn window_mean(x: &[[f64; FEATURES]], start: usize, end: usize, feature: usize) -> Result<f64, Fault> {
    let mut sum = 0.0;
    for row in x.get(start..end).ok_or(Fault::Index)? {
        sum += *row.get(feature).ok_or(Fault::Index)?;
    }
    let count = end.checked_sub(start).ok_or(Fault::Index)?;
    Ok(sum / count as f64)
}

fn turn(x: &[[f64; FEATURES]], i: usize) -> Result<f64, Fault> {
    let left_start = i.saturating_sub(4);
    let right_end = i.checked_add(4).ok_or(Fault::Overflow)?.min(x.len());
    let mut diff = [0.0; FEATURES];
    for feature in 0..FEATURES {
        let left = window_mean(x, left_start, i, feature)?;
        let right = window_mean(x, i, right_end, feature)?;
        *diff.get_mut(feature).ok_or(Fault::Index)? = left - right;
    }
    Ok(series::sum(&diff.map(|d| d * d)).sqrt())
}

fn round_cuts(cuts: &[f64]) -> Result<Vec<f64>, Fault> {
    cuts.iter().map(|&c| num::round_to(c, 3).map_err(|_| Fault::Overflow)).collect()
}

pub fn sections(
    colour: &mut [f32],
    energy: &[f64],
    voice: &[f32],
    beats: &[f64],
    bars: &[usize],
    duration: f64,
) -> Result<Vec<f64>, Fault> {
    if energy.len() != voice.len() {
        return Err(Fault::Value);
    }
    let n = energy.len();
    if n == 0 {
        return Err(Fault::Index);
    }
    if !duration.is_finite() {
        return Err(Fault::Value);
    }
    if colour.len() != ROWS.checked_mul(n).ok_or(Fault::Overflow)? {
        return Err(Fault::Value);
    }

    let mut grid: Vec<f64> = Vec::new();
    if bars.len() >= 8 {
        for &bar in bars {
            grid.push(*beats.get(bar).ok_or(Fault::Index)?);
        }
    } else {
        grid = beats.iter().step_by(4).copied().collect();
    }
    if grid.len() < 8 {
        grid = arange_two(duration)?;
    }

    let mut edges = Vec::with_capacity(grid.len().checked_add(2).ok_or(Fault::Overflow)?);
    edges.push(0.0);
    for &g in &grid {
        if 0.5 < g && g < duration - 1.0 {
            edges.push(g);
        }
    }
    edges.push(duration);

    let last = n.checked_sub(1).ok_or(Fault::Index)?;
    let frames: Vec<usize> = edges.iter().map(|&edge| frame_of(edge, last)).collect::<Result<Vec<usize>, Fault>>()?;

    // NumPy normalises the chroma columns in float32, before concatenation with the float64 energy.
    let mut rows: Vec<_> = colour.chunks_exact_mut(n).collect();
    for j in 0..n {
        let mut sum = 0.0f32;
        for row in rows.iter().take(CHROMA_ROWS) {
            sum += *row.get(j).ok_or(Fault::Index)?;
        }
        let denom = sum + 1e-9f32;
        for row in rows.iter_mut().take(CHROMA_ROWS) {
            *row.get_mut(j).ok_or(Fault::Index)? /= denom;
        }
    }
    for row in rows.iter_mut().skip(CHROMA_ROWS) {
        for value in row.iter_mut() {
            *value = value.ln_1p();
        }
    }

    // Segment means of the concatenated features, computed in f64 without
    // materialising a second 30-by-n matrix.
    let segment_count = frames.len().checked_sub(1).ok_or(Fault::Index)?;
    let mut x: Vec<[f64; FEATURES]> = Vec::with_capacity(segment_count);
    let mut buf: Vec<f64> = Vec::new();
    for &[a, b] in frames.array_windows() {
        let end = b.max(a.saturating_add(1));
        let count = end.saturating_sub(a);
        let mut features = [0.0; FEATURES];
        for (index, row) in rows.iter().enumerate() {
            buf.clear();
            buf.extend(row.get(a..end).ok_or(Fault::Index)?.iter().map(|&v| v as f64));
            set_feature(&mut features, index, series::sum(&buf) / count as f64)?;
        }
        set_feature(&mut features, 28, series::mean(energy.get(a..end).ok_or(Fault::Index)?))?;
        buf.clear();
        buf.extend(voice.get(a..end).ok_or(Fault::Index)?.iter().map(|&v| v as f64));
        set_feature(&mut features, 29, series::sum(&buf) / count as f64)?;
        x.push(features);
    }

    // NumPy reduces axis 0 of a C-order matrix down each column, not by a pairwise contiguous sum.
    let mut means = [0.0; FEATURES];
    let mut stds = [0.0; FEATURES];
    let len = x.len() as f64;
    for row in &x {
        for (sum, value) in means.iter_mut().zip(row) {
            *sum += value;
        }
    }
    means.iter_mut().for_each(|sum| *sum /= len);
    for row in &mut x {
        for ((value, mean), squares) in row.iter_mut().zip(&means).zip(&mut stds) {
            *value -= mean;
            *squares += *value * *value;
        }
    }
    stds.iter_mut().for_each(|s| *s = (*s / len).sqrt() + 1e-6);
    for row in &mut x {
        for ((value, std), weight) in row.iter_mut().zip(&stds).zip(&WEIGHTS) {
            *value = *value / std * weight;
        }
    }

    let mut novelty: Vec<f64> = Vec::with_capacity(x.len());
    novelty.push(0.0);
    for i in 1..x.len() {
        novelty.push(turn(&x, i)?);
    }

    let limit = if novelty.len() <= 1 {
        f64::NAN
    } else {
        let tail = novelty.get(1..).ok_or(Fault::Index)?;
        let mean = series::mean(tail);
        let mut squares = Vec::with_capacity(tail.len());
        for &value in tail {
            let deviation = value - mean;
            squares.push(deviation * deviation);
        }
        mean + 0.35 * (series::sum(&squares) / tail.len() as f64).sqrt()
    };

    // Highest novelty first; a stable sort keeps the first index on a tie.
    // NumPy's default `argsort` does not promise that order for ties.
    let mut order: Vec<_> = novelty.iter().copied().enumerate().filter(|(_, value)| *value > limit).collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut cuts: Vec<f64> = vec![0.0];
    for (i, novelty_i) in order {
        let t = *edges.get(i).ok_or(Fault::Index)?;
        let start = i.saturating_sub(2);
        let end = i.checked_add(3).ok_or(Fault::Overflow)?.min(novelty.len());
        let window = novelty.get(start..end).ok_or(Fault::Index)?;
        let peak = !novelty_i.is_nan() && !window.iter().any(|v| v.is_nan()) && window.iter().all(|&v| novelty_i >= v);
        if peak && cuts.iter().all(|&c| (t - c).abs() >= 7.0) && duration - t >= 5.0 {
            cuts.push(t);
        }
    }
    cuts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));

    loop {
        let mut wide = 0usize;
        let mut best_gap = cuts.get(1).copied().unwrap_or(duration) - *cuts.first().ok_or(Fault::Index)?;
        for k in 1..cuts.len() {
            let gap = cuts.get(k.checked_add(1).ok_or(Fault::Overflow)?).copied().unwrap_or(duration) - *cuts.get(k).ok_or(Fault::Index)?;
            if gap > best_gap {
                wide = k;
                best_gap = gap;
            }
        }
        let a = *cuts.get(wide).ok_or(Fault::Index)?;
        let b = cuts.get(wide.checked_add(1).ok_or(Fault::Overflow)?).copied().unwrap_or(duration);
        if b - a <= 34.0 {
            return round_cuts(&cuts);
        }
        // Python's `max` keeps the first index on a tie.
        let mut best: Option<usize> = None;
        for i in 1..x.len() {
            let edge = *edges.get(i).ok_or(Fault::Index)?;
            if a + 8.0 <= edge && edge <= b - 8.0 {
                match best {
                    None => best = Some(i),
                    Some(current) => {
                        if *novelty.get(i).ok_or(Fault::Index)? > *novelty.get(current).ok_or(Fault::Index)? {
                            best = Some(i);
                        }
                    }
                }
            }
        }
        let Some(best_i) = best else {
            return round_cuts(&cuts);
        };
        cuts.insert(wide.checked_add(1).ok_or(Fault::Overflow)?, *edges.get(best_i).ok_or(Fault::Index)?);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colour_of(n: usize) -> Vec<f32> {
        vec![0.0f32; ROWS.checked_mul(n).unwrap_or(0)]
    }

    #[test]
    fn a_step_in_energy_makes_a_cut() {
        let n = 1500;
        let mut energy = vec![0.0; n];
        for value in energy.iter_mut().skip(600) {
            *value = 1.0;
        }
        let beats: Vec<f64> = (0..25).map(|k| k as f64 * 2.0).collect();
        let bars: Vec<usize> = (0..25).collect();
        assert_eq!(sections(&mut colour_of(n), &energy, &vec![0.0f32; n], &beats, &bars, 50.0), Ok(vec![0.0, 20.0]));
    }

    #[test]
    fn a_long_silent_span_splits_until_the_remainder_fits() {
        let n = 2400;
        let beats: Vec<f64> = (0..40).map(|k| k as f64 * 2.0).collect();
        let bars: Vec<usize> = (0..40).collect();
        assert_eq!(
            sections(&mut colour_of(n), &vec![0.0; n], &vec![0.0f32; n], &beats, &bars, 80.0),
            Ok(vec![0.0, 8.0, 16.0, 24.0, 32.0, 40.0, 48.0])
        );
    }

    #[test]
    fn an_invalid_bar_is_not_looked_up_below_eight_bars() {
        let n = 300;
        assert_eq!(sections(&mut colour_of(n), &vec![0.0; n], &vec![0.0f32; n], &[0.0, 2.0, 4.0, 6.0, 8.0], &[99], 10.0), Ok(vec![0.0]));
    }

    #[test]
    fn malformed_inputs_are_rejected() {
        assert_eq!(sections(&mut [], &[0.0], &[0.0f32], &[], &[], 10.0), Err(Fault::Value));
        assert_eq!(sections(&mut [], &[], &[], &[], &[], 10.0), Err(Fault::Index));
        assert_eq!(sections(&mut [0.0f32; 28], &[0.0], &[], &[], &[], 10.0), Err(Fault::Value));
        assert_eq!(sections(&mut [0.0f32; 28], &[0.0], &[0.0f32], &[0.0, 2.0], &[0, 1, 2, 3, 4, 5, 6, 99], 10.0), Err(Fault::Index));
    }
}
