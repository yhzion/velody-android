//! Whether a dance is in time with its song (`backend/stage/dance_sync.py`). Reading sound and files stays in Python; what is
//! reckoned from them is here.
//!
//! The sound of a video is laid over the recording; two people who dance the same move at the same moments; and dancers move with the
//! music in a way that is the same for all songs, which was learned from the dances that were kept before.

use crate::motion::{self, Unread};
use crate::py::num;
use crate::series::{self, Fault, V3, argmax, clip, convolve_same, maximum, median, norm, py_max, py_min, sub};
use crate::skeleton::{self, Lengths, Posture, Turns};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::f64::consts::PI;

mod correlation;
mod dot;
#[cfg(test)]
mod tests;

pub const RATE: i64 = 11025;
/// 100 steps a second.
pub const HOP: i64 = 110;
/// Milliseconds by which picture and song may part from one end to the other.
pub const DRIFT_MS: f64 = 30.0;
/// Of everything that compares dancers.
pub const FPS: i64 = 50;
const RATE_F: f64 = 11025.0;
const FPS_F: f64 = 50.0;
const STEP_S: f64 = 1.0 / FPS_F;
/// Where the bands of the sound begin and end: `np.unique(np.geomspace(4, 512, 25).astype(int))`.
const EDGES: [usize; 24] = [4, 5, 7, 8, 10, 13, 16, 20, 24, 30, 36, 45, 55, 67, 82, 101, 124, 152, 186, 228, 279, 341, 418, 512];
const WINDOW: usize = 1024;
/// The sizes a transform may have: an hour of sound at 100 steps a second is far below.
const LARGEST: usize = 1 << 24;

/// Rows of as many numbers each.
#[derive(Clone, Debug, Default)]
pub struct Table<T> {
    pub width: usize,
    pub data: Vec<T>,
}

impl<T: Copy> Table<T> {
    pub fn rows(&self) -> usize {
        self.data.len().checked_div(self.width).unwrap_or(0)
    }

    pub fn row(&self, i: usize) -> &[T] {
        let from = i.saturating_mul(self.width);
        self.data.get(from..from.saturating_add(self.width)).unwrap_or(&[])
    }

    pub fn column(&self, c: usize) -> impl Iterator<Item = T> {
        self.data.iter().skip(c).step_by(self.width.max(1)).copied()
    }

    /// The rows `from..till`, clipped to what there is.
    fn part(&self, from: usize, till: usize) -> Table<T> {
        let till = till.min(self.rows());
        let from = from.min(till);
        let data = self.data.get(from.saturating_mul(self.width)..till.saturating_mul(self.width)).unwrap_or(&[]).to_vec();
        Table { width: self.width, data }
    }

    fn of_columns(columns: &[Vec<T>]) -> Table<T> {
        let rows = columns.first().map_or(0, Vec::len);
        let data = (0..rows).flat_map(|i| columns.iter().filter_map(move |c| c.get(i).copied())).collect();
        Table { width: columns.len(), data }
    }
}

// ------------------------------------------------------------------ the transform

type Complex = (f64, f64);

/// The discrete Fourier transform of as many values as a power of two, in place; backwards without the division.
struct Fft {
    turns: Vec<Complex>,
    size: usize,
}

impl Fft {
    /// The first power of two that holds `at_least` values: `1 << ceil(log2(at_least))`.
    fn holding(at_least: usize) -> Result<Fft, Fault> {
        if at_least == 0 {
            return Err(Fault::Overflow);
        }
        let size = at_least.checked_next_power_of_two().filter(|size| *size <= LARGEST).ok_or(Fault::Overflow)?;
        let turns = (0..size >> 1)
            .map(|k| {
                // A quarter turn has no real part. Even a tiny one can break a tie at a padded lag.
                if k << 2 == size {
                    return (0.0, -1.0);
                }
                let angle = -2.0 * PI * k as f64 / size as f64;
                (angle.cos(), angle.sin())
            })
            .collect();
        Ok(Fft { turns, size })
    }

    fn bit_reverse<T>(&self, values: &mut [T]) {
        let bits = self.size.trailing_zeros();
        for i in 0..self.size {
            let j = i.reverse_bits().checked_shr(usize::BITS.saturating_sub(bits)).unwrap_or(0);
            if i < j {
                values.swap(i, j);
            }
        }
    }

    fn run(&self, values: &mut [Complex], inverse: bool) {
        self.bit_reverse(values);
        let mut half = 1;
        while half < self.size {
            let step = (self.size >> 1).checked_div(half).unwrap_or(0);
            for block in values.chunks_exact_mut(half << 1) {
                let (low, high) = block.split_at_mut(half);
                for ((a, b), &(cos, sin)) in low.iter_mut().zip(high).zip(self.turns.iter().step_by(step.max(1))) {
                    let sin = if inverse { -sin } else { sin };
                    let turned = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                    *b = (a.0 - turned.0, a.1 - turned.1);
                    *a = (a.0 + turned.0, a.1 + turned.1);
                }
            }
            half <<= 1;
        }
    }

    /// Of real values, padded with nothing or cut to the size.
    fn forward(&self, values: impl Iterator<Item = f64>) -> Vec<Complex> {
        let mut out = Vec::with_capacity(self.size);
        self.forward_into(values, &mut out);
        out
    }

    fn forward_into(&self, values: impl Iterator<Item = f64>, out: &mut Vec<Complex>) {
        out.clear();
        out.extend(values.take(self.size).map(|v| (v, 0.0)));
        out.resize(self.size, (0.0, 0.0));
        self.run(out, false);
    }

    /// Back to the real values of a spectrum of real values.
    fn back(&self, mut spectrum: Vec<Complex>) -> Vec<f64> {
        self.run(&mut spectrum, true);
        spectrum.into_iter().map(|v| v.0 / self.size as f64).collect()
    }
}

/// `into += a * conj(b)`
fn add_cross(into: &mut [Complex], a: &[Complex], b: &[Complex]) {
    for ((into, a), b) in into.iter_mut().zip(a).zip(b) {
        into.0 += a.0 * b.0 + a.1 * b.1;
        into.1 += a.1 * b.0 - a.0 * b.1;
    }
}

fn frobenius(values: impl Iterator<Item = f64>) -> f64 {
    values.fold(0.0, |sum, v| sum + v * v).sqrt()
}

fn whole_number(v: f64) -> Result<i64, Fault> {
    let whole = num::round(v).map_err(|wrong| if matches!(wrong, num::NumError::Value) { Fault::Value } else { Fault::Overflow })?;
    i64::try_from(whole).map_err(|_wrong| Fault::Overflow)
}

fn count(v: f64) -> Result<usize, Fault> {
    let whole = num::trunc(v).map_err(|_wrong| Fault::Value)?;
    usize::try_from(whole).map_err(|_wrong| Fault::Value)
}

fn told(v: f64, digits: i64) -> Result<f64, Fault> {
    num::round_to(v, digits).map_err(|_wrong| Fault::Value)
}

/// `np.arange(start, stop, step)` of floats.
fn arange(start: f64, stop: f64, step: f64) -> Result<Vec<f64>, Fault> {
    let long = ((stop - start) / step).ceil();
    if long.is_nan() {
        return Err(Fault::Value);
    }
    if long > LARGEST as f64 {
        return Err(Fault::Overflow);
    }
    let long = count(long.max(0.0))?;
    let delta = (start + step) - start;
    Ok((0..long).map(|i| if i == 1 { start + step } else { start + i as f64 * delta }).collect())
}

// ------------------------------------------------------------------ sound over sound

/// When something begins to sound, in 23 bands, 100 steps a second. `x` is the sound at `RATE`.
pub fn bands(x: &[f32]) -> Result<Table<f32>, Fault> {
    let n = WINDOW;
    if x.len() < 110_250 {
        return Err(Fault::Value); // a recording without sound: less than ten seconds
    }
    let mut held = vec![0.0; n >> 1]; // silence before and after, half a window each
    held.extend_from_slice(x);
    held.resize(held.len().saturating_add(n >> 1), 0.0);
    let window: Vec<f32> = series::hanning(n).into_iter().map(narrow).collect();
    let fft = Fft::holding(n)?;
    let width = EDGES.len().saturating_sub(1);
    let mut table = Vec::new();
    let mut frame: Vec<f32> = Vec::with_capacity(n);
    let mut loud: Vec<f32> = Vec::with_capacity(n >> 1);
    for part in held.windows(n).step_by(110) {
        frame.clear();
        frame.extend(part.iter().zip(&window).map(|(x, w)| x * w));
        let spectrum = fft.forward(frame.iter().map(|&v| f64::from(v)));
        loud.clear();
        loud.extend(spectrum.iter().take((n >> 1).saturating_add(1)).map(|v| narrow(v.0.hypot(v.1))));
        table.extend(EDGES.windows(2).map(|edge| {
            let &[a, c] = edge else { return 0.0 };
            (20.0 * sum_f32(loud.get(a..c).unwrap_or(&[]))).ln_1p()
        }));
    }
    let mut change: Vec<f32> = table
        .iter()
        .zip(table.iter().take(width).chain(&table))
        .map(|(now, before)| if now < before { 0.0 } else { now - before })
        .collect();
    let rows = change.len().checked_div(width).unwrap_or(0) as f32;
    for c in 0..width {
        let column = || change.iter().skip(c).step_by(width.max(1));
        let mean = column().fold(0.0_f32, |sum, v| sum + v) / rows;
        let spread = (column().fold(0.0_f32, |sum, v| sum + (v - mean) * (v - mean)) / rows).sqrt();
        for v in change.iter_mut().skip(c).step_by(width.max(1)) {
            *v = (*v - mean) / (spread + 1e-6);
        }
    }
    Ok(Table { width, data: change })
}

/// The single float nearest to `v`, as numpy stores it.
#[expect(clippy::cast_possible_truncation, reason = "numpy keeps these arrays in float32: rounding to the nearest is meant")]
fn narrow(v: f64) -> f32 {
    v as f32
}

fn sum_f32(v: &[f32]) -> f32 {
    v.iter().fold(0.0, |sum, v| sum + v)
}

/// How many steps later b's beginning lies in a, and how clearly. `b` is at least as wide as `a`.
pub fn over(a: &Table<f32>, b: &Table<f32>) -> Result<(i64, f64), Fault> {
    let (la, lb) = (a.rows(), b.rows());
    let fft = Fft::holding(la.saturating_add(lb))?;
    if b.width < a.width {
        return Err(Fault::Index);
    }
    let (i, clear) = correlation::peak(&fft, a, b)?;
    let as_i64 = |v: usize| i64::try_from(v).unwrap_or(i64::MAX);
    let (i, n) = (as_i64(i), as_i64(fft.size));
    Ok((if i < (n >> 1).saturating_add(as_i64(la) >> 1) { i } else { i.saturating_sub(n) }, clear))
}

/// (offset in seconds, share of the song that lies there, its spans). A cut, another version or another speed shows as pieces that
/// lie elsewhere.
pub fn lay(video: &Table<f32>, song: &Table<f32>) -> Result<(f64, f64, Vec<[f64; 2]>), Fault> {
    let per = RATE_F / 110.0;
    let (whole, _) = over(video, song)?;
    let (piece, hop) = (801_usize, 400_usize); // 8 and 4 seconds
    let (mut lies, mut there) = (Vec::new(), 0_usize);
    let mut s = 0_usize;
    while s.saturating_add(piece) <= song.rows() {
        let a = i64::try_from(s).unwrap_or(i64::MAX).saturating_add(whole);
        // a slice of Python: a negative end counts from the end
        let from = a.saturating_sub(60).max(0);
        let till = a.saturating_add(801).saturating_add(60).max(0);
        let near = video.part(usize::try_from(from).unwrap_or(0), usize::try_from(till).unwrap_or(0));
        let found = if (near.rows() as f64) < 801.0 * 0.9 {
            false
        } else {
            let (o, r) = over(&near, &song.part(s, s.saturating_add(piece)))?;
            o.saturating_add(from).saturating_sub(a).unsigned_abs() <= 4 && r > 0.12
        };
        lies.push(found);
        there = there.saturating_add(usize::from(found));
        s = s.saturating_add(hop);
    }
    let mut spans: Vec<[f64; 2]> = Vec::new();
    for (k, _) in lies.iter().enumerate().filter(|(_, there)| **there) {
        let start = k.saturating_mul(hop);
        let (a, b) = (start as f64 / per, start.saturating_add(piece) as f64 / per);
        match spans.last_mut() {
            // what lies right on both sides lies right between them: a shout, a silence
            Some(last) if a <= last[1] + 8.0 => last[1] = b,
            _ => spans.push([a, b]),
        }
    }
    if let Some(first) = spans.first_mut().filter(|first| first[0] <= 8.0) {
        first[0] = py_max(0.0, -(whole as f64) / per);
    }
    let long = song.rows() as f64;
    if let Some(last) = spans.last_mut().filter(|last| long / per - last[1] <= 8.0) {
        let video_left = i64::try_from(video.rows()).unwrap_or(i64::MAX).saturating_sub(whole);
        let till = py_min(long, video_left as f64) / per;
        last[1] = py_max(last[1], till);
    }
    let share = there as f64 / lies.len().max(1) as f64;
    Ok((whole as f64 / per, share, spans))
}

/// `values[from..till]` of Python, where a negative index counts from the end.
fn slice(values: &[f32], from: i64, till: i64) -> &[f32] {
    let long = i64::try_from(values.len()).unwrap_or(i64::MAX);
    let at = |i: i64| usize::try_from(if i < 0 { i.saturating_add(long).max(0) } else { i.min(long) }).unwrap_or(0);
    values.get(at(from)..at(till)).unwrap_or(&[])
}

/// (offset, ms by which they part from the first to the last place, share of the places that say so), wave over wave. Where another
/// recording of the song sounds the waves do not match: then the offset stays as it was, and nobody says anything. `long` and
/// `reach` are seconds.
pub fn refined(video: &[f32], song: &[f32], offset: f64, spans: &[[f64; 2]], long: f64, reach: f64) -> Result<(f64, f64, f64), Fault> {
    let n = count(long * RATE_F)?;
    let r = count(reach * RATE_F)?;
    let fft = Fft::holding(n.saturating_add(r).saturating_mul(2))?;
    let step_hz = 1.0 / (fft.size as f64 * (1.0 / RATE_F));
    let band: Vec<bool> = (0..=fft.size >> 1).map(|k| k as f64 * step_hz).map(|f| f > 80.0 && f < 4000.0).collect();
    let window = series::hanning(n);
    let total = spans.iter().fold(0.0, |sum, [a, z]| sum + (z - a));
    let (n_i, r_i) = (i64::try_from(n).unwrap_or(i64::MAX), i64::try_from(r).unwrap_or(i64::MAX));
    let wide = n_i.saturating_add(r_i.saturating_mul(2));
    let mut found: Vec<(f64, f64)> = Vec::new();
    for &[a, z] in spans {
        for at in arange(a, z - long + 0.01, py_max(4.0, total / 24.0))? {
            let i = whole_number(at * RATE_F)?;
            let j = whole_number((at + offset) * RATE_F)?.saturating_sub(r_i);
            let x = slice(song, i, i.saturating_add(n_i));
            let y = slice(video, j.max(0), j.saturating_add(wide));
            if j < 0 || x.len() < n || (y.len() as i128) < i128::from(wide) {
                continue;
            }
            let x = fft.forward(x.iter().zip(&window).map(|(x, w)| f64::from(*x) * w));
            let y = fft.forward(y.iter().map(|&v| f64::from(v)));
            // conj(x) * y, its phase alone, of the band in which a song has its beats
            let mut g: Vec<Complex> = x
                .iter()
                .zip(&y)
                .take(band.len())
                .zip(&band)
                .map(|((x, y), band)| {
                    let g = (x.0 * y.0 + x.1 * y.1, x.0 * y.1 - x.1 * y.0);
                    let large = g.0.hypot(g.1) + 1e-9;
                    let keep = if *band { 1.0 } else { 0.0 };
                    (g.0 / large * keep, g.1 / large * keep)
                })
                .collect();
            // a real signal: the other half of its spectrum mirrors the first
            let mirrored: Vec<Complex> = g.iter().skip(1).take(g.len().saturating_sub(2)).rev().map(|v| (v.0, -v.1)).collect();
            g.extend(mirrored);
            let c: Vec<f64> = fft.back(g).into_iter().take(r.saturating_mul(2).saturating_add(1)).map(f64::abs).collect();
            let best = argmax(&c).ok_or(Fault::Value)?;
            found.push((at + long / 2.0, (best as f64 - r as f64) / RATE_F * 1000.0));
        }
    }
    if found.len() < 3 {
        return Ok((offset, 0.0, 0.0));
    }
    let t: Vec<f64> = found.iter().map(|(t, _)| *t).collect();
    let mean = series::mean(&t);
    // the line on which most of them lie
    let mut best = (0_usize, 0.0, 0.0);
    let mut rest = Vec::with_capacity(found.len());
    for (i, &(t_i, late_i)) in found.iter().enumerate() {
        for &(t_j, late_j) in found.iter().skip(i.saturating_add(1)) {
            let slope = (late_j - late_i) / (t_j - t_i);
            rest.clear();
            rest.extend(found.iter().map(|(t, late)| late - slope * t));
            let level = median(&mut rest.clone());
            let near = rest.iter().filter(|left| (**left - level).abs() < 1.5).count();
            let next = (near, -slope.abs(), level + slope * mean);
            let larger = if next.0 != best.0 {
                next.0 > best.0
            } else if next.1 != best.1 {
                next.1 > best.1
            } else {
                next.2 != best.2 && next.2 > best.2
            };
            if larger {
                best = next;
            }
        }
    }
    let share = best.0 as f64 / t.len() as f64;
    if share < 0.4 {
        return Ok((offset, 0.0, 0.0));
    }
    let (low, high) = t.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), &t| (series::minimum(low, t), maximum(high, t)));
    Ok((offset + best.2 / 1000.0, best.1.abs() * (high - low), told(share, 2)?))
}

/// The sound at half the steps and half the bands: each the mean of two.
pub fn halved(sound: &Table<f32>) -> Result<Table<f32>, Fault> {
    let rows = sound.rows() >> 1;
    if rows == 0 {
        return Err(Fault::Value);
    }
    let mut data = Vec::new();
    for i in 0..rows {
        let (a, b) = (sound.row(i.saturating_mul(2)), sound.row(i.saturating_mul(2).saturating_add(1)));
        let both: Vec<f32> = a.iter().zip(b).map(|(a, b)| (a + b) / 2.0).collect();
        data.extend(both.as_chunks::<2>().0.iter().map(|[a, b]| (a + b) / 2.0));
    }
    Ok(Table { width: sound.width >> 1, data })
}

/// The sound in few bytes, 50 steps a second in half the bands, so that another recording can be laid over it later.
pub fn print_of(sound: &Table<f32>) -> Result<String, Fault> {
    let x = halved(sound)?;
    let bytes: Vec<u8> = x
        .data
        .iter()
        .map(|&v| {
            let v = clip(f64::from((v * 32.0).round_ties_even()), -127.0, 127.0);
            num::trunc(v).ok().and_then(|v| i8::try_from(v).ok()).unwrap_or(0).cast_unsigned()
        })
        .collect();
    Ok(format!("{}:{}", STANDARD.encode(bytes), x.width))
}

/// Why a print of a sound cannot be laid over.
#[derive(Debug)]
pub enum Unlaid {
    Python(Fault),
    Text(Unread),
}

impl From<Fault> for Unlaid {
    fn from(fault: Fault) -> Self {
        Unlaid::Python(fault)
    }
}

/// How many seconds later the same begins in this recording than in the printed one; `None` for another version.
pub fn later(sound: &Table<f32>, printed: &str) -> Result<Option<f64>, Unlaid> {
    let (text, wide) = printed.rsplit_once(':').ok_or(Fault::Value)?;
    let half = halved(sound)?;
    let bytes = motion::decoded(text).map_err(Unlaid::Text)?;
    let wide = num::int_of(wide).map_err(|_wrong| Fault::Value)?;
    let wide = usize::try_from(wide).ok().filter(|wide| *wide > 0 && bytes.len().checked_rem(*wide) == Some(0)).ok_or(Fault::Value)?;
    let other = Table { width: wide, data: bytes.iter().map(|b| f32::from(b.cast_signed())).collect() };
    let (steps, clear) = over(&half, &other)?;
    Ok((clear >= 0.2).then(|| steps.saturating_mul(2).saturating_mul(HOP) as f64 / RATE_F))
}

// ------------------------------------------------------------------ dancer beside dancer

/// A body in the time of a song, with what `places` needs.
pub struct Danced<'a> {
    pub t: &'a [f64],
    pub way: &'a [V3],
    pub turns: &'a [Turns],
    pub lengths: Lengths,
}

/// Each column under a window of `n` steps.
pub fn smooth(columns: &mut [Vec<f64>], n: usize) -> Result<(), Fault> {
    let mut w = series::hanning(n.saturating_add(2));
    w.pop();
    w.remove(0);
    if w.is_empty() {
        return Err(Fault::Value); // `np.convolve` of nothing
    }
    let whole = series::sum(&w);
    w.iter_mut().for_each(|w| *w /= whole);
    for column in columns {
        let padded = series::pad_edge(column, n >> 1)?;
        // NumPy uses direct convolution up to 11 taps, then a dot product. The Hann window is symmetric.
        *column = if n <= 11 { series::convolve_valid(&padded, &w) } else { padded.windows(n).map(|part| dot::window(part, &w)).collect() };
    }
    Ok(())
}

/// Where the dancer is seen, half a second away from every hole; `body_t` are the times of the pictures.
pub fn seen(body_t: &[f64], t: &[f64]) -> Result<Vec<bool>, Fault> {
    let last = body_t.len().checked_sub(1).ok_or(Fault::Index)?;
    let (&first, &end) = (body_t.first().ok_or(Fault::Index)?, body_t.last().ok_or(Fault::Index)?);
    let holes: Vec<f64> = t
        .iter()
        .map(|&t| {
            let i = series::place_of(body_t, t, false).max(1).min(last);
            let before = i.checked_sub(1).map_or(end, |i| body_t.get(i).copied().unwrap_or(f64::NAN));
            let there = body_t.get(i).is_some_and(|now| now - before < 0.2) && t >= first && t <= end;
            if there { 0.0 } else { 1.0 }
        })
        .collect();
    Ok(convolve_same(&holes, &[1.0; 51])?.into_iter().map(|near| near == 0.0).collect())
}

/// The places of the dancer's joints picture by picture, at the times of the body.
fn places(body: &Danced) -> Result<Vec<Posture>, Fault> {
    let places = skeleton::places(body.turns, body.way, &body.lengths);
    if body.t.len() != places.len() {
        return Err(Fault::Value);
    }
    Ok(places)
}

fn resample(at: &[f64], t: &[f64], values: &[f64]) -> Result<Vec<f64>, Fault> {
    if t.is_empty() {
        return Err(Fault::Value);
    }
    Ok(at.iter().map(|&x| series::interp(x, t, values)).collect())
}

/// Where elbows, wrists, knees and ankles are from the pelvis, smoothed, step by step (`t`), and how fast they move. As in a mirror
/// when `mirrored`. 16 columns.
fn moves(body: &Danced, t: &[f64], there: &[bool], mirrored: bool) -> Result<Vec<Vec<f64>>, Fault> {
    let places = places(body)?;
    let joints: [fn(&skeleton::Limb) -> V3; 4] = [|l| l.elbow, |l| l.wrist, |l| l.knee, |l| l.ankle];
    let sides = if mirrored { [1, 0] } else { [0, 1] };
    let mut columns = Vec::with_capacity(16);
    for joint in joints {
        for s in sides {
            for c in [0, 1] {
                let sign = if mirrored && c == 0 { -1.0 } else { 1.0 };
                let own: Vec<f64> = places
                    .iter()
                    .map(|p| {
                        let [l, r] = &p.side;
                        let v = sub(joint(if s == 0 { l } else { r }), p.pelvis);
                        v.get(c).copied().unwrap_or(f64::NAN) * sign
                    })
                    .collect();
                columns.push(resample(t, body.t, &own)?);
            }
        }
    }
    smooth(&mut columns, 5)?;
    for column in &mut columns {
        *column = series::gradient(column, 1.0)?.into_iter().zip(there).map(|(v, there)| if *there { v } else { v * 0.0 }).collect();
    }
    Ok(columns)
}

/// How two bodies in the time of the same song go together.
#[derive(Debug)]
pub struct Between {
    /// By how much the other is later.
    pub late_ms: i64,
    /// How much alike they move there, 0 to 1 ...
    pub like: f64,
    /// ... and when one of them is turned as in a mirror.
    pub unlike: f64,
    pub seconds: f64,
}

/// `None` when they are never seen at the same time. The other is looked for up to `reach` seconds.
pub fn between(one: &Danced, other: &Danced, reach: f64) -> Result<Option<Between>, Fault> {
    let (&a0, &b0) = (one.t.first().ok_or(Fault::Index)?, other.t.first().ok_or(Fault::Index)?);
    let (&a1, &b1) = (one.t.last().ok_or(Fault::Index)?, other.t.last().ok_or(Fault::Index)?);
    let (begin, end) = (py_max(a0, b0) - 1.0, py_min(a1, b1) + 1.0);
    if end - begin < 6.0 {
        return Ok(None);
    }
    let t = arange(begin, end, STEP_S)?;
    let there: Vec<bool> = seen(one.t, &t)?.into_iter().zip(seen(other.t, &t)?).map(|(a, b)| a && b).collect();
    let pictures = there.iter().filter(|there| **there).count();
    if pictures < 200 {
        return Ok(None);
    }
    let a = moves(one, &t, &there, false)?;
    let most = whole_number(reach * FPS_F)?;
    let steps: Vec<i64> = (most.saturating_neg()..=most).collect();
    let size = |m: &[Vec<f64>]| frobenius((0..t.len()).flat_map(|i| m.iter().filter_map(move |c| c.get(i).copied())));
    let fits = |b: Vec<Vec<f64>>| -> Vec<f64> {
        let large = py_max(1e-9, size(&a) * size(&b));
        let n = i64::try_from(t.len()).unwrap_or(i64::MAX);
        steps
            .iter()
            .map(|d| {
                // the other one `d` steps later, around the end
                let start = usize::try_from(d.rem_euclid(n.max(1))).unwrap_or(0);
                let products: Vec<f64> =
                    a.iter().zip(&b).flat_map(|(a, b)| a.iter().zip(b.iter().cycle().skip(start)).map(|(a, b)| a * b)).collect();
                series::sum(&products) / large
            })
            .collect()
    };
    let same = fits(moves(other, &t, &there, false)?);
    let turned = fits(moves(other, &t, &there, true)?);
    let highest = |v: &[f64]| v.iter().fold(f64::NEG_INFINITY, |high, &v| maximum(high, v));
    let (most_same, most_turned) = (highest(&same), highest(&turned));
    let c = if most_same >= most_turned { &same } else { &turned };
    let best = argmax(c).ok_or(Fault::Value)?;
    let (k, fine) = summit(c, best, 1)?;
    let late = steps.get(k).copied().ok_or(Fault::Index)? as f64 + fine;
    Ok(Some(Between {
        late_ms: whole_number(late / FPS_F * 1000.0)?,
        like: told(most_same, 2)?,
        unlike: told(most_turned, 2)?,
        seconds: told(pictures as f64 / FPS_F, 1)?,
    }))
}

/// The place of the summit near `best`, kept `margin` away from the ends, and how far the top of the parabola through it lies.
fn summit(c: &[f64], best: usize, margin: usize) -> Result<(usize, f64), Fault> {
    let top = c.len().checked_sub(margin.saturating_add(1)).ok_or(Fault::Index)?;
    let k = best.max(margin).min(top);
    let at = |k: usize| c.get(k).copied().ok_or(Fault::Index);
    let (before, here, after) = (at(k.checked_sub(1).ok_or(Fault::Index)?)?, at(k)?, at(k.saturating_add(1))?);
    Ok((k, 0.5 * (before - after) / py_min(-1e-9, before - 2.0 * here + after)))
}

// ------------------------------------------------------------------ dancer and music

/// Steps of the music around a moment that tell how a dancer moves there, to each side.
const LAGS: i64 = 30;
/// Steps: a dance that lies up to 120 ms away is in time; it is looked for up to 320 ms, half a beat and more.
const NEAR: i64 = 6;
const FAR: i64 = 16;
/// By so much its place has to be clearer than every other one.
const SURE: f64 = 0.5;
/// How far a dance is shifted against its music when it is judged, in steps to each side.
const SHIFTS: usize = 300;

/// The beats of a song as the ear heard them, in seconds.
pub struct Beats<'a> {
    pub duration: f64,
    pub beats: &'a [f64],
    /// Which of the beats are the ones of a bar.
    pub downbeats: &'a [i64],
}

/// What sounds at every step, in six bands, and where beats, the halves between them and the ones lie; then the same at every lag.
pub fn music(sound: &Table<f32>, beats: &Beats) -> Result<Table<f64>, Fault> {
    let t = arange(0.0, beats.duration, STEP_S)?;
    let b = beats.beats;
    let long = i64::try_from(b.len()).unwrap_or(i64::MAX);
    let mut ones = Vec::new();
    for &d in beats.downbeats.iter().filter(|d| **d < long) {
        let at = if d < 0 { d.saturating_add(long) } else { d };
        ones.push(usize::try_from(at).ok().and_then(|at| b.get(at)).copied().ok_or(Fault::Index)?);
    }
    let pictures = sound.rows();
    if pictures == 0 {
        return Err(Fault::Value);
    }
    let times: Vec<f64> = (0..pictures).map(|i| i.saturating_mul(110) as f64 / RATE_F).collect();
    let (each, extra) = (sound.width.checked_div(6).unwrap_or(0), sound.width.checked_rem(6).unwrap_or(0));
    let mut columns: Vec<Vec<f64>> = Vec::with_capacity(9);
    let mut from = 0_usize;
    for band in 0..6 {
        let wide = each.saturating_add(usize::from(band < extra));
        let mean: Vec<f64> = (0..pictures)
            .map(|i| {
                let part = sound.row(i).get(from..from.saturating_add(wide)).unwrap_or(&[]);
                f64::from(sum_f32(part) / wide as f32)
            })
            .collect();
        from = from.saturating_add(wide);
        let level = convolve_same(&mean, &[1.0 / 3.0; 3])?;
        if level.len() != times.len() {
            return Err(Fault::Value);
        }
        columns.push(t.iter().map(|&x| series::interp(x, &times, &level)).collect());
    }
    let halves: Vec<f64> = b.windows(2).map(|w| if let &[a, b] = w { (b + a) / 2.0 } else { f64::NAN }).collect();
    let around: [f64; 9] = std::array::from_fn(|i| {
        let far = (i as f64 - 4.0) / 1.25;
        (-0.5 * (far * far)).exp()
    });
    for places in [b, &halves, &ones] {
        let mut hits = vec![0.0; t.len()];
        for &place in places {
            let at = num::trunc((place * FPS_F).round_ties_even()).ok().and_then(|at| usize::try_from(at).ok());
            if let Some(hit) = at.and_then(|at| hits.get_mut(at)) {
                *hit += 1.0;
            }
        }
        let spread = convolve_same(&hits, &around)?;
        if spread.len() != t.len() {
            return Err(Fault::Value);
        }
        columns.push(spread);
    }
    let n = t.len() as f64;
    for column in &mut columns {
        let mean = column.iter().fold(0.0, |sum, v| sum + v) / n;
        let spread = (column.iter().fold(0.0, |sum, v| sum + (v - mean) * (v - mean)) / n).sqrt();
        column.iter_mut().for_each(|v| *v = (*v - mean) / (spread + 1e-6));
    }
    let steps = t.len();
    let width = columns.len().saturating_mul(61);
    let mut data = Vec::with_capacity(steps.saturating_mul(width));
    let around = i64::try_from(steps).unwrap_or(i64::MAX).max(1);
    for i in 0..i64::try_from(steps).unwrap_or(i64::MAX) {
        for lag in -LAGS..=LAGS {
            // np.roll: what lay `lag` steps before, around the end
            let from = usize::try_from(i.saturating_sub(lag).rem_euclid(around)).unwrap_or(0);
            data.extend(columns.iter().filter_map(|c| c.get(from)));
        }
    }
    Ok(Table { width, data })
}

/// Joints whose speed is told together.
const PARTS: [std::ops::Range<usize>; 3] = [0..4, 4..8, 8..11];
/// The places of pelvis, neck and head among the joints that are read.
const DOWN: [usize; 3] = [9, 10, 8];

/// How the parts of the body speed up, brake, sink and rise at every step (`t`), and where that was seen.
pub fn motion(body: &Danced, t: &[f64]) -> Result<(Table<f64>, Vec<bool>), Fault> {
    let places = places(body)?;
    let (&first, &last) = (body.t.first().ok_or(Fault::Index)?, body.t.last().ok_or(Fault::Index)?);
    let own = arange(first, last, STEP_S)?;
    // wrists, elbows, knees, ankles, head, pelvis, neck
    let names: [fn(&Posture) -> V3; 11] = [
        |p| p.side[0].wrist,
        |p| p.side[1].wrist,
        |p| p.side[0].elbow,
        |p| p.side[1].elbow,
        |p| p.side[0].knee,
        |p| p.side[1].knee,
        |p| p.side[0].ankle,
        |p| p.side[1].ankle,
        |p| p.head,
        |p| p.pelvis,
        |p| p.neck,
    ];
    let mut v = Vec::with_capacity(22);
    for joint in names {
        for c in [0, 1] {
            let of: Vec<f64> = places.iter().map(|p| joint(p).get(c).copied().unwrap_or(f64::NAN)).collect();
            v.push(resample(&own, body.t, &of)?);
        }
    }
    smooth(&mut v, 5)?;
    let go: Vec<Vec<f64>> = v.iter().map(|c| series::gradient(c, STEP_S)).collect::<Result<_, _>>()?;
    let fast: Vec<Vec<f64>> = go.as_chunks::<2>().0.iter().map(|[x, y]| x.iter().zip(y).map(|(x, y)| norm([*x, *y])).collect()).collect();
    let more: Vec<Vec<f64>> = fast.iter().map(|c| series::gradient(c, STEP_S)).collect::<Result<_, _>>()?;
    let mut y: Vec<Vec<f64>> = Vec::with_capacity(22);
    for (of, sign) in [(&fast, 1.0), (&more, -1.0), (&more, 1.0)] {
        for part in PARTS {
            let joints = of.get(part).ok_or(Fault::Index)?;
            y.push(
                (0..own.len())
                    .map(|i| joints.iter().fold(0.0, |sum, c| sum + maximum(0.0, c.get(i).copied().unwrap_or(f64::NAN) * sign).sqrt()))
                    .collect(),
            );
        }
    }
    let get = |of: &[Vec<f64>], i: usize| of.get(i).cloned().ok_or(Fault::Index);
    let heights = |i: usize| i.saturating_mul(2).saturating_add(1);
    for joint in DOWN {
        y.push(get(&go, heights(joint))?);
    }
    for joint in DOWN {
        y.push(series::gradient(&get(&go, heights(joint))?, STEP_S)?);
    }
    for joint in DOWN {
        y.push(get(&v, heights(joint))?);
    }
    let both = |a: usize, b: usize| -> Result<Vec<f64>, Fault> { Ok(get(&go, a)?.iter().zip(get(&go, b)?).map(|(a, b)| a + b).collect()) };
    y.push(both(heights(0), heights(1))?);
    y.push(both(heights(4), heights(5))?);
    y.push(get(&go, DOWN[0].saturating_mul(2))?.into_iter().map(f64::abs).collect());
    y.push(get(&go, DOWN[2].saturating_mul(2))?.into_iter().map(f64::abs).collect());

    let mut y: Vec<Vec<f64>> = y.iter().map(|c| resample(t, &own, c)).collect::<Result<_, _>>()?;
    let there = seen(body.t, t)?;
    if there.len() != t.len() {
        return Err(Fault::Index);
    }
    let mut calm = y.clone();
    smooth(&mut calm, 101)?; // two seconds
    for (column, calm) in y.iter_mut().zip(calm) {
        column.iter_mut().zip(calm).for_each(|(v, calm)| *v -= calm);
        let inside: Vec<f64> = column.iter().zip(&there).filter(|(_, there)| **there).map(|(v, _)| *v).collect();
        let n = inside.len() as f64;
        let mean = inside.iter().fold(0.0, |sum, v| sum + v) / n;
        let spread = (inside.iter().fold(0.0, |sum, v| sum + (v - mean) * (v - mean)) / n).sqrt();
        for (v, there) in column.iter_mut().zip(&there) {
            *v = clip(*v / (spread + 1e-9), -3.0, 3.0) * if *there { 1.0 } else { 0.0 };
        }
    }
    Ok((Table::of_columns(&y), there))
}

/// How well a dance fits its music if it is taken to be later by -300 to 300 steps; one is what chance gives.
pub fn fit(motion: &Table<f64>, expected: &Table<f64>) -> Result<Vec<f64>, Fault> {
    let steps = motion.rows();
    let fft = Fft::holding(steps.saturating_mul(2))?;
    if expected.rows() != steps || expected.width != motion.width {
        return Err(Fault::Value);
    }
    if fft.size <= SHIFTS {
        return Err(Fault::Index);
    }
    let mut spectrum = vec![(0.0, 0.0); fft.size];
    for c in 0..motion.width {
        let (a, b) = (fft.forward(motion.column(c)), fft.forward(expected.column(c)));
        add_cross(&mut spectrum, &a, &b);
    }
    let c = fft.back(spectrum);
    let late = c.iter().skip(c.len().saturating_sub(SHIFTS)).chain(c.iter().take(SHIFTS.saturating_add(1)));
    let out: Vec<f64> = late.copied().collect();
    let far: Vec<f64> = out.iter().enumerate().filter(|(i, _)| i.abs_diff(SHIFTS) > 50).map(|(_, v)| v * v).collect();
    let chance = series::mean(&far).sqrt() + 1e-9;
    Ok(out.into_iter().map(|v| v / chance).collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Says {
    InTime,
    OutOfTime,
    Unclear,
}

impl Says {
    pub fn words(self) -> &'static str {
        match self {
            Says::InTime => "in time",
            Says::OutOfTime => "out of time",
            Says::Unclear => "unclear",
        }
    }
}

/// What the music says of a dance.
#[derive(Debug)]
pub struct Judged {
    pub late_ms: i64,
    pub clear: f64,
    pub says: Says,
}

/// What the fit of a dance says, if it is taken to be `shifted` steps later.
pub fn judged(places: &[f64], shifted: i64) -> Result<Judged, Fault> {
    let long = i64::try_from(places.len()).unwrap_or(i64::MAX);
    let z: Vec<f64> = (-FAR..=FAR)
        .map(|d| {
            let at = 300_i64.saturating_add(d).saturating_sub(shifted);
            let at = if at < 0 { at.saturating_add(long) } else { at };
            usize::try_from(at).ok().and_then(|at| places.get(at)).copied().ok_or(Fault::Index)
        })
        .collect::<Result<_, _>>()?;
    let highest = |near: bool| {
        let of = (-FAR..=FAR).zip(&z).filter(|(d, _)| (d.saturating_abs() <= NEAR) == near);
        of.fold(f64::NEG_INFINITY, |high, (_, &v)| maximum(high, v))
    };
    let clear = highest(true) - highest(false);
    let best = argmax(&z).ok_or(Fault::Value)?;
    let (k, fine) = summit(&z, best, 1)?;
    let d = i64::try_from(k).unwrap_or(i64::MAX).saturating_sub(FAR) as f64;
    let late_ms = whole_number((d + clip(fine, -1.0, 1.0)) / FPS_F * 1000.0)?;
    let says = if clear > SURE {
        Says::InTime
    } else if clear < -SURE {
        Says::OutOfTime
    } else {
        Says::Unclear
    };
    Ok(Judged { late_ms, clear: told(clear, 2)?, says })
}

/// `a @ b`
fn product(a: &Table<f64>, b: &Table<f64>) -> Table<f64> {
    let width = b.width;
    let mut data = vec![0.0; a.rows().saturating_mul(width)];
    for (i, out) in data.chunks_exact_mut(width.max(1)).enumerate() {
        for (j, &left) in a.row(i).iter().enumerate() {
            out.iter_mut().zip(b.row(j)).for_each(|(out, right)| *out += left * right);
        }
    }
    Table { width, data }
}

/// What the music says of a dance, by the way `way` in which dancers move with music.
pub fn heard(body: &Danced, sound: &Table<f32>, beats: &Beats, way: &Table<f64>) -> Result<Judged, Fault> {
    let x = music(sound, beats)?;
    let t: Vec<f64> = (0..x.rows()).map(|i| i as f64 / FPS_F).collect();
    let (y, there) = motion(body, &t)?;
    if there.iter().filter(|there| **there).count() < 1000 {
        return Ok(Judged { late_ms: 0, clear: 0.0, says: Says::Unclear });
    }
    if way.rows() != x.width {
        return Err(Fault::Value);
    }
    judged(&fit(&y, &product(&x, way))?, 0)
}

// ------------------------------------------------------------------ learning

/// What one song tells of how dancers move with music: sums over the steps in which the dancer was seen, and over all.
struct Lesson {
    x: Table<f64>,
    y: Table<f64>,
    xx: Table<f64>,
    xy: Table<f64>,
    yy: Table<f64>,
    seen: usize,
}

/// `a.T @ b` over the rows that `keep`.
fn gram(a: &Table<f64>, b: &Table<f64>, keep: &[bool]) -> Table<f64> {
    let width = b.width;
    let mut data = vec![0.0; a.width.saturating_mul(width)];
    for (i, _) in keep.iter().enumerate().filter(|(_, keep)| **keep) {
        let right = b.row(i);
        for (&left, out) in a.row(i).iter().zip(data.chunks_exact_mut(width.max(1))) {
            out.iter_mut().zip(right).for_each(|(out, right)| *out += left * right);
        }
    }
    Table { width, data }
}

/// `x` of `a @ x = b`, `a` square: elimination with the largest of each column first.
fn solve(mut a: Table<f64>, mut b: Table<f64>) -> Result<Table<f64>, Singular> {
    let n = a.width;
    let width = b.width;
    let cell = |t: &Table<f64>, i: usize, j: usize| t.row(i).get(j).copied().unwrap_or(f64::NAN);
    let swap = |t: &mut Table<f64>, i: usize, j: usize| {
        for c in 0..t.width {
            t.data.swap(i.saturating_mul(t.width).saturating_add(c), j.saturating_mul(t.width).saturating_add(c));
        }
    };
    for k in 0..n {
        let pivot = (k..n).fold(k, |best, i| if cell(&a, i, k).abs() > cell(&a, best, k).abs() { i } else { best });
        if cell(&a, pivot, k) == 0.0 {
            return Err(Singular);
        }
        swap(&mut a, k, pivot);
        swap(&mut b, k, pivot);
        let over: Vec<f64> = a.row(k).to_vec();
        let right: Vec<f64> = b.row(k).to_vec();
        let head = over.get(k).copied().unwrap_or(f64::NAN);
        for i in k.saturating_add(1)..n {
            let factor = cell(&a, i, k) / head;
            if factor == 0.0 {
                continue;
            }
            let from = i.saturating_mul(n);
            if let Some(row) = a.data.get_mut(from..from.saturating_add(n)) {
                row.iter_mut().zip(&over).skip(k).for_each(|(v, o)| *v -= factor * o);
            }
            let from = i.saturating_mul(width);
            if let Some(row) = b.data.get_mut(from..from.saturating_add(width)) {
                row.iter_mut().zip(&right).for_each(|(v, r)| *v -= factor * r);
            }
        }
    }
    for k in (0..n).rev() {
        let head = cell(&a, k, k);
        let from = k.saturating_mul(width);
        for c in 0..width {
            let rest = (k.saturating_add(1)..n).fold(cell(&b, k, c), |rest, j| rest - cell(&a, k, j) * cell(&b, j, c));
            if let Some(v) = b.data.get_mut(from.saturating_add(c)) {
                *v = rest / head;
            }
        }
    }
    Ok(b)
}

/// `numpy.linalg.LinAlgError`
#[derive(Debug)]
pub struct Singular;

/// Why nothing was learned.
#[derive(Debug)]
pub enum Unlearned {
    Python(Fault),
    Singular,
}

impl From<Fault> for Unlearned {
    fn from(fault: Fault) -> Self {
        Unlearned::Python(fault)
    }
}

impl From<Singular> for Unlearned {
    fn from(_: Singular) -> Self {
        Unlearned::Singular
    }
}

fn with_on_diagonal(mut a: Table<f64>, v: f64) -> Table<f64> {
    let step = a.width.saturating_add(1);
    a.data.iter_mut().step_by(step).for_each(|x| *x += v);
    a
}

/// `a - b` of two tables of one shape.
fn less(a: &Table<f64>, b: &Table<f64>) -> Table<f64> {
    Table { width: a.width, data: a.data.iter().zip(&b.data).map(|(a, b)| a - b).collect() }
}

fn total<'a>(tables: impl Iterator<Item = &'a Table<f64>>) -> Table<f64> {
    let mut out: Table<f64> = Table::default();
    for t in tables {
        if out.data.is_empty() {
            out = t.clone();
        } else {
            out.data.iter_mut().zip(&t.data).for_each(|(a, b)| *a += b);
        }
    }
    out
}

/// A song to learn from.
pub struct Song<'a> {
    pub name: &'a str,
    pub body: Danced<'a>,
    pub sound: &'a Table<f32>,
    pub beats: Beats<'a>,
}

/// The way itself, and by the name of every song how it fits by what the others taught.
pub type Learned = (Table<f64>, Vec<(String, Vec<f64>)>);

/// The way dancers move with music, and how each song fits by what the others taught (`fit`), by its name; of two of one name the later.
pub fn learn(songs: &[Song]) -> Result<Learned, Unlearned> {
    let mut lessons = Vec::with_capacity(songs.len());
    for song in songs {
        let x = music(song.sound, &song.beats)?;
        let t: Vec<f64> = (0..x.rows()).map(|i| i as f64 / FPS_F).collect();
        let (y, there) = motion(&song.body, &t)?;
        let every = vec![true; y.rows()];
        let (xx, xy, yy) = (gram(&x, &x, &there), gram(&x, &y, &there), gram(&y, &y, &every));
        lessons.push(Lesson { x, y, xx, xy, yy, seen: there.iter().filter(|there| **there).count() });
    }
    let steps: usize = lessons.iter().map(|l| l.seen).sum();
    if lessons.is_empty() {
        return Err(Fault::ZeroDivision.into());
    }
    let (xx, xy, yy) = (total(lessons.iter().map(|l| &l.xx)), total(lessons.iter().map(|l| &l.xy)), total(lessons.iter().map(|l| &l.yy)));
    // what moves together counts once
    let mut mean = yy;
    mean.data.iter_mut().for_each(|v| *v /= steps as f64);
    let size = mean.width;
    let identity = with_on_diagonal(Table { width: size, data: vec![0.0; size.saturating_mul(size)] }, 1.0);
    let apart = solve(with_on_diagonal(mean, 0.1), identity)?;
    let way =
        |xx: Table<f64>, xy: Table<f64>| -> Result<Table<f64>, Unlearned> { Ok(product(&solve(with_on_diagonal(xx, 1e6), xy)?, &apart)) };
    let mut fits: Vec<(String, Vec<f64>)> = Vec::new();
    for (song, lesson) in songs.iter().zip(&lessons) {
        let others = way(less(&xx, &lesson.xx), less(&xy, &lesson.xy))?;
        let places = fit(&lesson.y, &product(&lesson.x, &others))?;
        match fits.iter_mut().find(|(name, _)| name == song.name) {
            Some(had) => had.1 = places,
            None => fits.push((song.name.to_owned(), places)),
        }
    }
    Ok((way(xx, xy)?, fits))
}
