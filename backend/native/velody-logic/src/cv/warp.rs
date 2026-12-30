//! `cv2.warpAffine` for a cut that is only moved and scaled, black outside of the picture.

use super::{Bgr, byte, floor};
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
    let (step, [left, top]) = cut.back();
    let place = |n: usize, from: f64| {
        let (at, off) = floor(n as f64 * step + from);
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
        for (out, &(at, across)) in out.iter_mut().zip(&columns) {
            let ([a, b], [c, d]) = (taken(upper, at), taken(lower, at));
            for ((((out, a), b), c), d) in out.iter_mut().zip(a).zip(b).zip(c).zip(d) {
                let (above, below) = (a + across * (b - a), c + across * (d - c));
                *out = byte(above + down * (below - above));
            }
        }
    }
    Some(out)
}

/// The weights of the four pixels around a place that lies `t` after the second.
fn weights(t: f32) -> [f32; 4] {
    let (a, u) = (-0.75_f32, 1.0 - t);
    [a * t * u * u, ((a + 2.0) * t - (a + 3.0)) * t * t + 1.0, ((a + 2.0) * u - (a + 3.0)) * u * u + 1.0, a * t * t * u]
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
                    *sum += (a * p + b * q + c * r + d * s) * down;
                }
            }
            *out = sum.map(byte);
        }
    }
    Some(out)
}
