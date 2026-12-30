//! `cv2.cornerMinEigenVal` and `cv2.goodFeaturesToTrack`: the corners of a picture, the strongest first.

use super::{Gray, mirrored};
use crate::py::num::to_f32;

/// The slopes to the right and down (`cv2.Sobel`, 3 by 3), scaled as the corners want them.
fn slopes(gray: &Gray) -> Vec<[f32; 2]> {
    const UNIT: f64 = 1.0 / (4.0 * 3.0 * 255.0);
    let (one, two) = (to_f32(UNIT), to_f32(2.0 * UNIT));
    let wide = gray.wide;
    // eight registers of four are fused, and the rest of a line is not
    let fused = wide & !31;
    let mut lines: Vec<(Vec<f32>, Vec<f32>)> = Vec::with_capacity(gray.high);
    for row in gray.rows() {
        let at = |x: Option<usize>| {
            let x = x.map_or(1, |x| if x < wide { x } else { wide.saturating_sub(2) }).min(wide.saturating_sub(1));
            row.get(x).map_or(0.0, |&[v]| f32::from(v))
        };
        let (mut across, mut smooth) = (Vec::with_capacity(wide), Vec::with_capacity(wide));
        for x in 0..wide {
            let (l, m, r) = (at(x.checked_sub(1)), at(Some(x)), at(x.checked_add(1)));
            across.push(r - l);
            smooth.push(if x < fused { r.mul_add(one, m.mul_add(two, l * one)) } else { l * one + m * two + r * one });
        }
        lines.push((across, smooth));
    }
    let mut out = Vec::with_capacity(gray.bytes.len());
    for (y, (middle, _)) in (0_isize..).zip(&lines) {
        let near = |y: isize| lines.get(mirrored(y, gray.high));
        let (Some(above), Some(below)) = (near(y.saturating_sub(1)), near(y.saturating_add(1))) else { continue };
        for (((a, m), b), (up, down)) in above.0.iter().zip(middle).zip(&below.0).zip(above.1.iter().zip(&below.1)) {
            out.push([(a + b).mul_add(one, m * two), down - up]);
        }
    }
    out
}

/// `cv2.cornerMinEigenVal(gray, 3)`, line by line.
#[must_use]
pub fn corners(gray: &Gray) -> Vec<f32> {
    let products: Vec<[f64; 3]> = slopes(gray).into_iter().map(|[x, y]| [x * x, x * y, y * y].map(f64::from)).collect();
    let row = |y: usize| {
        let from = y.saturating_mul(gray.wide);
        products.get(from..from.saturating_add(gray.wide)).unwrap_or_default()
    };
    let mut out = Vec::with_capacity(products.len());
    let mut sums = vec![[0.0_f64; 3]; gray.wide];
    for y in 0..isize::try_from(gray.high).unwrap_or(isize::MAX) {
        sums.fill([0.0; 3]);
        for y in [y.saturating_sub(1), y, y.saturating_add(1)] {
            for (sum, more) in sums.iter_mut().zip(row(mirrored(y, gray.high))) {
                for (sum, more) in sum.iter_mut().zip(more) {
                    *sum += more;
                }
            }
        }
        for x in 0..isize::try_from(gray.wide).unwrap_or(isize::MAX) {
            let mut all = [0.0_f64; 3];
            for x in [x.saturating_sub(1), x, x.saturating_add(1)] {
                for (all, more) in all.iter_mut().zip(sums.get(mirrored(x, gray.wide)).into_iter().flatten()) {
                    *all += more;
                }
            }
            let [a, b, c] = all.map(to_f32);
            let (a, c) = (a * 0.5, c * 0.5);
            let apart = a - c;
            out.push((a + c) - (apart * apart + b * b).sqrt());
        }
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
