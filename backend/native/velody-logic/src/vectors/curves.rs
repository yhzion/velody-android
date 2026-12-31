//! Fit the half-pixel contours from `tools/stage/vectors/curves.py` before SVG rounding.

use super::cv::contours::{area, bounds, components, filled};
use super::cv::morph::double;
use crate::py::num;

const REACH: usize = 10;
type Point = [f64; 2];
pub type Cubic = [f64; 8];

fn smooth<const D: usize>(p: &[[f64; D]], sigma: f64) -> Option<Vec<[f64; D]>> {
    let radius = usize::try_from(num::trunc(2.5 * sigma).ok()?).ok()?.min(p.len().checked_sub(1)? >> 1);
    let r = i32::try_from(radius).ok()?;
    let mut kernel: Vec<_> = (r.checked_neg()?..=r).map(|j| (-0.5 * (f64::from(j) / sigma).powi(2)).exp()).collect();
    let total: f64 = kernel.iter().sum();
    for weight in &mut kernel {
        *weight /= total;
    }
    // The curve is closed: its end comes before its beginning.
    let mut round = Vec::with_capacity(p.len().checked_add(kernel.len())?);
    round.extend_from_slice(p.get(p.len().checked_sub(radius)?..)?);
    round.extend_from_slice(p);
    round.extend_from_slice(p.get(..radius)?);
    let mean = |near: &[[f64; D]]| {
        let mut point = [0.0; D];
        for (&weight, sample) in kernel.iter().zip(near) {
            for (sum, value) in point.iter_mut().zip(sample) {
                *sum += weight * value;
            }
        }
        point
    };
    Some(round.windows(kernel.len()).map(mean).collect())
}

fn corners(p: &[Point], ease: &[[f64; 1]]) -> Option<Vec<usize>> {
    let n = p.len();
    let arm = 6.min(n >> 2);
    let mut found = Vec::new();
    if arm < 2 {
        return Some(found);
    }
    let mut cos = vec![1.0; n];
    let behind = n.checked_sub(arm)?;
    for (i, (&[x, y], angle)) in p.iter().zip(&mut cos).enumerate() {
        let [px, py] = *p.get(i.checked_add(behind)?.checked_rem(n)?)?;
        let [nx, ny] = *p.get(i.checked_add(arm)?.checked_rem(n)?)?;
        let (ax, ay, bx, by) = (x - px, y - py, nx - x, ny - y);
        let size = ax.hypot(ay) * bx.hypot(by);
        if size > 1e-9 && ease.get(i)?[0] < 2.0 {
            *angle = (ax * bx + ay * by) / size;
        }
    }
    'point: for (i, &angle) in cos.iter().enumerate() {
        if angle < 0.62 {
            for d in 1..=arm {
                let prev = i.checked_add(n)?.checked_sub(d)?.checked_rem(n)?;
                let next = i.checked_add(d)?.checked_rem(n)?;
                if *cos.get(prev)? < angle || *cos.get(next)? <= angle {
                    continue 'point;
                }
            }
            found.push(i);
        }
    }
    Some(found)
}

fn toward([x, y]: Point, [u, v]: Point) -> Point {
    let (dx, dy) = (u - x, v - y);
    let size = dx.hypot(dy);
    if size > 1e-9 { [dx / size, dy / size] } else { [1.0, 0.0] }
}

#[derive(Clone, Copy)]
struct Sample {
    point: Point,
    limit: f64,
}

fn basis(s: f64) -> [f64; 4] {
    let r = 1.0 - s;
    [r * r * r, 3.0 * s * r * r, 3.0 * s * s * r, s * s * s]
}

fn bend(run: &[Sample], u: &[f64], [tx, ty]: Point, [vx, vy]: Point) -> Option<Cubic> {
    let [x, y] = run.first()?.point;
    let [dx, dy] = run.last()?.point;
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (sample, &s) in run.iter().zip(u) {
        let [b0, b1, b2, b3] = basis(s);
        let ex = sample.point[0] - x * (b0 + b1) - dx * (b2 + b3);
        let ey = sample.point[1] - y * (b0 + b1) - dy * (b2 + b3);
        c00 += b1 * b1;
        c01 += b1 * b2;
        c11 += b2 * b2;
        x0 += b1 * (tx * ex + ty * ey);
        x1 += b2 * (vx * ex + vy * ey);
    }
    c01 *= tx * vx + ty * vy;
    let det = c00 * c11 - c01 * c01;
    let chord = (dx - x).hypot(dy - y);
    let (mut l1, mut l2) = if det.abs() > 1e-12 { ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det) } else { (-1.0, -1.0) };
    if l1 < 0.02 * chord || l2 < 0.02 * chord || l1 > 3.0 * chord || l2 > 3.0 * chord {
        l1 = chord / 3.0;
        l2 = l1;
    }
    Some([x, y, x + tx * l1, y + ty * l1, dx + vx * l2, dy + vy * l2, dx, dy])
}

fn refine(run: &[Sample], params: &mut [f64], [x, y, a, b, c, d, ex, ey]: Cubic) -> (f64, usize) {
    let (mut worst, mut cut) = (0.0, run.len() >> 1);
    for (i, (sample, param)) in run.iter().zip(params).enumerate().skip(1).take(run.len().saturating_sub(2)) {
        let s = *param;
        let r = 1.0 - s;
        let [b0, b1, b2, b3] = basis(s);
        let rx = x * b0 + a * b1 + c * b2 + ex * b3 - sample.point[0];
        let ry = y * b0 + b * b1 + d * b2 + ey * b3 - sample.point[1];
        let far = (rx * rx + ry * ry) / (sample.limit * sample.limit);
        if far > worst {
            (worst, cut) = (far, i);
        }
        let ux = 3.0 * (r * r * (a - x) + 2.0 * r * s * (c - a) + s * s * (ex - c));
        let uy = 3.0 * (r * r * (b - y) + 2.0 * r * s * (d - b) + s * s * (ey - d));
        let vx = 6.0 * (r * (c - 2.0 * a + x) + s * (ex - 2.0 * c + a));
        let vy = 6.0 * (r * (d - 2.0 * b + y) + s * (ey - 2.0 * d + b));
        let den = ux * ux + uy * uy + rx * vx + ry * vy;
        if den.abs() > 1e-12 {
            *param = (s - (rx * ux + ry * uy) / den).clamp(0.0, 1.0);
        }
    }
    (worst, cut)
}

fn fit(points: &[Sample], first: Point, last: Point, out: &mut Vec<Cubic>) -> Option<()> {
    let mut jobs = vec![(points, first, last)];
    let mut params = Vec::with_capacity(points.len());
    while let Some((run, a, b)) = jobs.pop() {
        let [x, y] = run.first()?.point;
        let [ex, ey] = run.last()?.point;
        let (dx, dy) = (ex - x, ey - y);
        let chord = dx.hypot(dy);
        let slack = (0.25 + chord / 200.0).min(0.7);
        if chord > 8.0 && run.iter().all(|p| (dx * (p.point[1] - y) - dy * (p.point[0] - x)).abs() <= slack * chord) {
            out.push([x, y, x + dx / 3.0, y + dy / 3.0, ex - dx / 3.0, ey - dy / 3.0, ex, ey]);
            continue;
        }
        params.clear();
        params.push(0.0);
        let mut length = 0.0;
        for [p, q] in run.array_windows() {
            length += (q.point[0] - p.point[0]).hypot(q.point[1] - p.point[1]);
            params.push(length);
        }
        if length < 1e-9 {
            continue;
        }
        for t in &mut params {
            *t /= length;
        }
        let mut curve = bend(run, &params, a, b)?;
        let (mut worst, mut cut) = refine(run, &mut params, curve);
        for _ in 1..5 {
            if worst <= 1.0 || worst > 30.0 {
                break;
            }
            curve = bend(run, &params, a, b)?;
            (worst, cut) = refine(run, &mut params, curve);
        }
        if worst <= 1.0 || run.len() < 5 {
            out.push(curve);
            continue;
        }
        let split = cut.clamp(2, run.len().checked_sub(3)?);
        let reach = REACH.min(split).min(run.len().checked_sub(1)?.checked_sub(split)?);
        let [tx, ty] = toward(run.get(split.checked_add(reach)?)?.point, run.get(split.checked_sub(reach)?)?.point);
        jobs.push((run.get(split..)?, [-tx, -ty], b));
        jobs.push((run.get(..=split)?, a, [tx, ty]));
    }
    Some(())
}

/// One closed outline, in contour order. `loose` is one local tolerance multiplier per point.
pub fn closed(raw: &[Point], loose: &[f64], tol: f64) -> Option<Vec<Cubic>> {
    let n = raw.len();
    if n < 3 || n != loose.len() || !tol.is_finite() || tol <= 0.0 || loose.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return None;
    }
    let fine = smooth(raw, 4.0 * tol)?;
    let wide = smooth(raw, 15.0 * tol)?;
    let ease = smooth(loose.as_chunks::<1>().0, 4.0)?;
    let sharp = corners(&smooth(raw, 1.2)?, &ease)?;
    let blended: Vec<_> = fine
        .iter()
        .zip(wide)
        .zip(&ease)
        .map(|((&[x, y], [a, b]), &[e])| {
            let w = ((e - 1.3) / 2.0).clamp(0.0, 1.0);
            [x * (1.0 - w) + a * w, y * (1.0 - w) + b * w]
        })
        .collect();
    let mut points = Vec::with_capacity(n.checked_add(1)?);
    let mut prev = *blended.last()?;
    for ((&[x, y], &[nx, ny]), &[e]) in blended.iter().zip(blended.iter().cycle().skip(1)).zip(&ease) {
        let (dx, dy) = (nx - prev[0], ny - prev[1]);
        let size = dx.hypot(dy).max(1e-9);
        points.push(Sample { point: [x - dy / size * 0.25, y + dx / size * 0.25], limit: e * tol });
        prev = [x, y];
    }
    if !sharp.is_empty() {
        let light = smooth(raw, 0.8)?;
        for &i in &sharp {
            let [x, y] = *light.get(i)?;
            let [a, b] = *fine.get(i)?;
            points.get_mut(i)?.point = [x + (x - a) * 0.6, y + (y - b) * 0.6];
        }
    }
    let mut out = Vec::new();
    let start = sharp.first().copied().unwrap_or(0);
    points.rotate_left(start);
    points.push(*points.first()?);
    let mut lo = 0;
    for end in sharp.iter().copied().skip(1).chain(std::iter::once(n.checked_add(start)?)) {
        let hi = end.checked_sub(start)?;
        let run = points.get(lo..=hi)?;
        let (a, b) = if sharp.is_empty() {
            let reach = REACH.min(n.checked_div(3)?);
            let [x, y] = toward(run.get(reach)?.point, run.get(n.checked_sub(reach)?)?.point);
            ([-x, -y], [x, y])
        } else {
            let m = hi.checked_sub(lo)?;
            (toward(run.first()?.point, run.get(REACH.min(m))?.point), toward(run.last()?.point, run.get(m.saturating_sub(REACH))?.point))
        };
        fit(run, a, b, &mut out)?;
        lo = hi;
    }
    Some(out)
}

/// All closed curves of a mask of 0 and 1. Holes that later shapes will cover are not cut out.
pub fn outline(width: usize, shape: &[u8], later: &[bool], loose: &[f32], tol: f64) -> Option<Vec<Vec<Cubic>>> {
    let big = double(width, shape)?;
    let wide = width.checked_mul(2)?;
    let cell = |x: usize, y: usize| (y >> 1).checked_mul(width)?.checked_add(x >> 1);
    let mut curves = Vec::new();
    for contour in components(wide, &big)? {
        let points = &contour.points;
        if contour.parent.is_some() {
            let [left, top, ..] = bounds(points)?;
            let (left, top) = (usize::try_from(left).ok()?, usize::try_from(top).ok()?);
            let (across, hole) = filled(points)?;
            let (mut size, mut covered) = (0_usize, true);
            for (y, row) in hole.chunks_exact(across).enumerate() {
                let y = y.checked_add(top)?;
                for (x, _) in row.iter().enumerate().filter(|(_, on)| **on != 0) {
                    let x = x.checked_add(left)?;
                    if *big.get(y.checked_mul(wide)?.checked_add(x)?)? == 0 {
                        size = size.checked_add(1)?;
                        covered &= *later.get(cell(x, y)?)?;
                    }
                }
            }
            if size < 24 || covered {
                continue;
            }
        } else if points.len() < 8 || area(points) < 12.0 {
            continue;
        }
        let raw: Vec<Point> = points.iter().map(|p| p.map(|v| (f64::from(v) + 0.5) / 2.0)).collect();
        let slack = |&[x, y]: &[i32; 2]| loose.get(cell(usize::try_from(x).ok()?, usize::try_from(y).ok()?)?).map(|v| f64::from(*v));
        let slack: Vec<f64> = points.iter().map(slack).collect::<Option<_>>()?;
        let pieces = closed(&raw, &slack, tol)?;
        if !pieces.is_empty() {
            curves.push(pieces);
        }
    }
    Some(curves)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_visible_turn_starts_a_piece() {
        let square = [[0., 0.], [1., 0.], [2., 0.], [2., 1.], [2., 2.], [1., 2.], [0., 2.], [0., 1.]];
        assert_eq!(corners(&square, &[[1.]; 8]), Some(vec![]));
        let mut ease = [[2.]; 8];
        ease[6] = [1.];
        assert_eq!(corners(&square, &ease), Some(vec![6]));
    }

    #[test]
    fn a_straight_run_keeps_its_ends_but_a_stationary_run_disappears() {
        let p = |x| Sample { point: [x, 4.0], limit: 0.6 };
        let mut curves = Vec::new();
        fit(&[p(1.), p(1.), p(1.)], [1., 0.], [-1., 0.], &mut curves).unwrap();
        fit(&[p(2.), p(4.), p(11.)], [0., 1.], [0., 1.], &mut curves).unwrap();
        assert_eq!(curves, vec![[2., 4., 5., 4., 8., 4., 11., 4.]]);
    }
}
