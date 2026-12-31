//! `cv2.cornerMinEigenVal` and `cv2.goodFeaturesToTrack`: the corners of a picture, the strongest first.

use super::{Gray, fused, mirrored};
use crate::py::num::to_f32;

/// A line with one number more at both ends, mirrored without repeating the edge.
fn framed<T: Copy>(line: &[T], out: &mut Vec<T>) {
    let last = line.len().saturating_sub(1);
    out.clear();
    out.extend(line.get(1.min(last)));
    out.extend_from_slice(line);
    out.extend(line.get(last.saturating_sub(1)));
}

/// The line `y` of numbers that lie `wide` to a line, mirrored beyond the first and the last.
fn line<T>(of: &[T], y: isize, (wide, high): (usize, usize)) -> &[T] {
    let from = mirrored(y, high).saturating_mul(wide);
    of.get(from..from.saturating_add(wide)).unwrap_or_default()
}

/// The products of the slopes to the right and down (`cv2.Sobel`, 3 by 3), scaled as the corners want them.
fn products(gray: &Gray) -> Vec<[f64; 3]> {
    const UNIT: f64 = 1.0 / (4.0 * 3.0 * 255.0);
    let (one, two) = (to_f32(UNIT), to_f32(2.0 * UNIT));
    let size = (gray.wide, gray.high);
    // eight registers of four are fused, and the rest of a line is not
    let whole = gray.wide & !31;
    let (mut across, mut smooth) = (Vec::with_capacity(gray.bytes.len()), Vec::with_capacity(gray.bytes.len()));
    let (mut numbers, mut wider) = (Vec::new(), Vec::new());
    for row in gray.rows() {
        numbers.clear();
        numbers.extend(row.iter().map(|&[v]| f32::from(v)));
        framed(&numbers, &mut wider);
        across.extend(wider.array_windows().map(|[l, _, r]| r - l));
        smooth.extend(wider.array_windows().take(whole).map(|&[l, m, r]| fused(r, one, fused(m, two, l * one))));
        smooth.extend(wider.array_windows().skip(whole).map(|[l, m, r]| l * one + m * two + r * one));
    }
    let mut out = Vec::with_capacity(gray.bytes.len());
    for y in 0..isize::try_from(gray.high).unwrap_or(isize::MAX) {
        let (above, below) = (y.saturating_sub(1), y.saturating_add(1));
        let sides = line(&across, above, size).iter().zip(line(&across, y, size)).zip(line(&across, below, size));
        for (((a, m), b), (up, down)) in sides.zip(line(&smooth, above, size).iter().zip(line(&smooth, below, size))) {
            let (x, y) = (fused(a + b, one, m * two), down - up);
            out.push([x * x, x * y, y * y].map(f64::from));
        }
    }
    out
}

/// `cv2.cornerMinEigenVal(gray, 3)`, line by line.
#[must_use]
pub fn corners(gray: &Gray) -> Vec<f32> {
    let products = products(gray);
    let row = |y: isize| line(&products, y, (gray.wide, gray.high));
    let add = |a: [f64; 3], b: [f64; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    let mut out = Vec::with_capacity(products.len());
    let (mut sums, mut wider) = (Vec::new(), Vec::new());
    for y in 0..isize::try_from(gray.high).unwrap_or(isize::MAX) {
        let rows = row(y.saturating_sub(1)).iter().zip(row(y)).zip(row(y.saturating_add(1)));
        sums.clear();
        sums.extend(rows.map(|((&a, &b), &c)| add(add(a, b), c)));
        framed(&sums, &mut wider);
        out.extend(wider.array_windows().map(|&[l, m, r]| {
            let [a, b, c] = add(add(l, m), r).map(to_f32);
            let (a, c) = (a * 0.5, c * 0.5);
            let apart = a - c;
            (a + c) - (apart * apart + b * b).sqrt()
        }));
    }
    out
}

/// `cv2.goodFeaturesToTrack(gray, most, quality, apart, mask=mask)`: (column, line) of each. The mask is as large as the picture;
/// corners lie only where it is not 0.
#[must_use]
pub fn features(gray: &Gray, most: usize, quality: f64, apart: f64, mask: &[u8]) -> Vec<[f32; 2]> {
    let mut strong = corners(gray);
    let best = strong.iter().zip(mask).filter(|(_, m)| **m != 0).fold(0.0_f32, |best, (&v, _)| if v > best { v } else { best });
    let least = to_f32(f64::from(best) * quality);
    for v in &mut strong {
        if *v <= least {
            *v = 0.0;
        }
    }
    let wide = gray.wide;
    let row = |y: usize| strong.chunks_exact(wide).nth(y).unwrap_or_default();
    let mut found: Vec<(f32, usize, usize)> = Vec::new();
    for y in 1..gray.high.saturating_sub(1) {
        let around = [row(y.saturating_sub(1)), row(y), row(y.saturating_add(1))];
        let allowed = mask.chunks_exact(wide).nth(y).unwrap_or_default();
        for (x, (&v, _)) in row(y).iter().zip(allowed).enumerate().filter(|(_, (v, m))| **v != 0.0 && **m != 0) {
            let near = x.checked_sub(1).zip(x.checked_add(2));
            let peak =
                near.is_some_and(|(from, to)| around.iter().all(|row| row.get(from..to).is_some_and(|near| near.iter().all(|&o| o <= v))));
            if peak {
                found.push((v, y, x));
            }
        }
    }
    // the later one of two that are as strong
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| (b.1, b.2).cmp(&(a.1, a.2))));
    let mut out: Vec<[f32; 2]> = Vec::new();
    for (_, y, x) in found {
        let (x, y) = (x as f32, y as f32);
        if out.iter().all(|[a, b]| f64::from((x - a) * (x - a) + (y - b) * (y - b)) >= apart * apart) {
            out.push([x, y]);
            if out.len() == most {
                break;
            }
        }
    }
    out
}
