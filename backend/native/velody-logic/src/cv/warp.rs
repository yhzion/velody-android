//! `cv2.warpAffine` for a cut that is only moved and scaled, black outside of the picture. It multiplies and adds in one step.

use super::{Bgr, byte, floor, fused};
use crate::py::num::to_f32;

/// Where the cut lies: a point of the picture times `k`, moved by `by` (columns, lines).
#[derive(Clone, Copy, Debug)]
pub struct Cut {
    pub k: f64,
    pub by: [f64; 2],
    pub wide: usize,
    pub high: usize,
}

impl Cut {
    /// `invertAffineTransform`: how far one step of the cut goes in the picture, and where its first column and line lie.
    fn back(self) -> (f64, [f64; 2]) {
        let step = self.k * (1.0 / (self.k * self.k));
        (step, self.by.map(|by| -step * by))
    }
}

type Pixel = [u8; 3];

/// The pixels of a line from `at`, black where the picture has none.
fn taken<const N: usize>(row: &[Pixel], at: isize) -> [[f32; 3]; N] {
    let mut out = [[0.0; 3]; N];
    for (n, out) in out.iter_mut().enumerate() {
        if let Some(pixel) = usize::try_from(at.saturating_add_unsigned(n)).ok().and_then(|x| row.get(x)) {
            *out = pixel.map(f32::from);
        }
    }
    out
}

fn line(picture: &Bgr, at: isize) -> &[Pixel] {
    usize::try_from(at).map_or(&[], |y| picture.row(y))
}

/// With `INTER_LINEAR`.
#[must_use]
pub fn linear(picture: &Bgr, cut: Cut) -> Option<Bgr> {
    // the library that OpenCV has this done by turns the way back round once more, and again
    let (step, from) = cut.back();
    let square = step * step;
    let [left, top] = from.map(|from| -(step * from) / square);
    let step = 1.0 / (step / square);
    let place = |n: usize, first: f64| {
        let (at, off) = floor((n as f64 - first) * step);
        (at, to_f32(off))
    };
    let columns: Vec<_> = (0..cut.wide).map(|x| place(x, left)).collect();
    let mut out = Bgr::filled(cut.wide, cut.high, [0; 3])?;
    for (y, out) in out.rows_mut().enumerate() {
        let (at, down) = place(y, top);
        let (upper, lower) = (line(picture, at), line(picture, at.saturating_add(1)));
        if upper.is_empty() && lower.is_empty() {
            continue;
        }
        let between = !upper.is_empty() && !lower.is_empty();
        for (out, &(at, across)) in out.iter_mut().zip(&columns) {
            let ([a, b], [c, d]) = (taken(upper, at), taken(lower, at));
            let beside = at < 0 || usize::try_from(at).is_ok_and(|at| at.saturating_add(1) >= picture.wide);
            for ((((out, a), b), c), d) in out.iter_mut().zip(a).zip(b).zip(c).zip(d) {
                // at the sides alone the lines are blended before the columns
                let ((b, c), first, second) = if beside && between { ((c, b), down, across) } else { ((b, c), across, down) };
                let (one, other) = (fused(first, b - a, a), fused(first, d - c, c));
                *out = byte(fused(second, other - one, one));
            }
        }
    }
    Some(out)
}

/// The weights of the four pixels around a place that lies `t` after the second.
fn weights(t: f32) -> [f32; 4] {
    let (a, u) = (-0.75_f32, 1.0 - t);
    let first = a * (t * (u * u));
    let second = (a + 2.0).mul_add(t, -(a + 3.0)).mul_add(t * t, 1.0);
    let last = a * (u * (t * t));
    [first, second, 1.0 - first - second - last, last]
}

/// With `INTER_CUBIC`; its places are reckoned in `float32`.
#[must_use]
pub fn cubic(picture: &Bgr, cut: Cut) -> Option<Bgr> {
    let (step, [left, top]) = cut.back();
    let place = |n: usize, from: f64| {
        let x = n as f32 * to_f32(step) + to_f32(from);
        let (at, _) = floor(f64::from(x));
        (at.saturating_sub(1), weights(x - x.floor()))
    };
    let columns: Vec<_> = (0..cut.wide).map(|x| place(x, left)).collect();
    let mut out = Bgr::filled(cut.wide, cut.high, [0; 3])?;
    for (y, out) in out.rows_mut().enumerate() {
        let (at, down) = place(y, top);
        let lines = [0_usize, 1, 2, 3].map(|n| line(picture, at.saturating_add_unsigned(n)));
        for (out, &(at, across)) in out.iter_mut().zip(&columns) {
            let mut sum = [0.0_f32; 3];
            for (row, down) in lines.iter().zip(down) {
                let [a, b, c, d]: [[f32; 3]; 4] = taken(row, at);
                let [p, q, r, s] = across;
                for ((((sum, a), b), c), d) in sum.iter_mut().zip(a).zip(b).zip(c).zip(d) {
                    *sum = d.mul_add(s, c.mul_add(r, b.mul_add(q, a * p))).mul_add(down, *sum);
                }
            }
            *out = sum.map(byte);
        }
    }
    Some(out)
}
