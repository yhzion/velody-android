//! What numpy does to series of numbers and to rotations. The sums are added up in numpy's order where a decision may hang on the
//! last digit; a NaN stays one where numpy keeps it (`f64::max` and `min` would drop it).

use crate::py::num;
use std::f64::consts::PI;

pub type V3 = [f64; 3];
/// A matrix, row by row.
pub type M3 = [[f64; 3]; 3];

/// What Python raises where numpy or Python cannot go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Value,
    Index,
    Overflow,
    ZeroDivision,
}

impl Fault {
    pub fn name(self) -> &'static str {
        match self {
            Fault::Value => "ValueError",
            Fault::Index => "IndexError",
            Fault::Overflow => "OverflowError",
            Fault::ZeroDivision => "ZeroDivisionError",
        }
    }
}

/// `np.maximum`.
pub fn maximum(a: f64, b: f64) -> f64 {
    if a >= b || a.is_nan() { a } else { b }
}

/// `np.minimum`.
pub fn minimum(a: f64, b: f64) -> f64 {
    if a <= b || a.is_nan() { a } else { b }
}

/// `np.clip`.
pub fn clip(x: f64, low: f64, high: f64) -> f64 {
    minimum(maximum(x, low), high)
}

/// Python's `max(a, b)`: `a` unless `b` is larger.
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's `min(a, b)`.
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Numbers added up as `numpy` does it along a row, in their own precision: in halves of whole eights, each eight side by side.
pub fn pairwise<T: Copy + Default>(v: &[T], add: impl Fn(T, T) -> T + Copy) -> T {
    let all = |rest: &[T], from: T| rest.iter().copied().fold(from, add);
    if v.len() < 8 {
        return all(v, T::default());
    }
    if v.len() > 128 {
        let (left, right) = v.split_at((v.len() >> 1) & !7);
        return add(pairwise(left, add), pairwise(right, add));
    }
    let (eights, rest) = v.as_chunks::<8>();
    let mut sums = [T::default(); 8];
    for eight in eights {
        for (sum, &x) in sums.iter_mut().zip(eight) {
            *sum = add(*sum, x);
        }
    }
    let [a, b, c, d, e, f, g, h] = sums;
    all(rest, add(add(add(a, b), add(c, d)), add(add(e, f), add(g, h))))
}

pub fn sum(v: &[f64]) -> f64 {
    pairwise(v, |a, b| a + b)
}

pub fn mean(v: &[f64]) -> f64 {
    sum(v) / v.len() as f64
}

/// The order of `np.sort`: every NaN at the end.
pub fn sort(v: &mut [f64]) {
    v.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan())));
}

/// `np.median`, in place; NaN for nothing and where one is NaN.
pub fn median(v: &mut [f64]) -> f64 {
    sort(v);
    if v.last().is_none_or(|x| x.is_nan()) {
        return f64::NAN;
    }
    let half = v.len() >> 1;
    let upper = v.get(half).copied().unwrap_or(f64::NAN);
    if v.len() & 1 == 1 {
        return upper;
    }
    (v.get(half.saturating_sub(1)).copied().unwrap_or(f64::NAN) + upper) / 2.0
}

/// `np.percentile`, in place: nothing of nothing is an `IndexError`.
pub fn percentile(v: &mut [f64], q: f64) -> Result<f64, Fault> {
    sort(v);
    let (&first, &last) = (v.first().ok_or(Fault::Index)?, v.last().ok_or(Fault::Index)?);
    if last.is_nan() {
        return Ok(f64::NAN);
    }
    let top = v.len().saturating_sub(1);
    let place = top as f64 * (q / 100.0);
    if place >= top as f64 {
        return Ok(last);
    }
    let below = place.floor();
    let at = num::trunc(below).ok().and_then(|at| usize::try_from(at).ok()).unwrap_or(0);
    let a = v.get(at).copied().unwrap_or(first);
    let b = v.get(at.saturating_add(1)).copied().unwrap_or(last);
    let t = place - below;
    Ok(if t >= 0.5 { b - (b - a) * (1.0 - t) } else { a + (b - a) * t })
}

/// `np.linalg.norm` along a row.
pub fn norm<const N: usize>(v: [f64; N]) -> f64 {
    sum(&v.map(|x| x * x)).sqrt()
}

/// A vector of length 1 the same way; nothing stays nothing.
pub fn unit<const N: usize>(v: [f64; N]) -> [f64; N] {
    let long = maximum(norm(v), 1e-9);
    v.map(|x| x / long)
}

pub fn sub<const N: usize>(a: [f64; N], b: [f64; N]) -> [f64; N] {
    let mut out = a;
    out.iter_mut().zip(b).for_each(|(x, y)| *x -= y);
    out
}

pub fn add<const N: usize>(a: [f64; N], b: [f64; N]) -> [f64; N] {
    let mut out = a;
    out.iter_mut().zip(b).for_each(|(x, y)| *x += y);
    out
}

pub fn scale<const N: usize>(a: [f64; N], k: f64) -> [f64; N] {
    a.map(|x| x * k)
}

pub fn dot<const N: usize>(a: [f64; N], b: [f64; N]) -> f64 {
    a.into_iter().zip(b).fold(0.0, |sum, (x, y)| sum + x * y)
}

pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn transpose(m: M3) -> M3 {
    [[m[0][0], m[1][0], m[2][0]], [m[0][1], m[1][1], m[2][1]], [m[0][2], m[1][2], m[2][2]]]
}

/// `m @ v` of one vector. numpy lets BLAS do it, which rounds once for a product and its sum, the middle one first: the places of
/// rest in a dance that stands still hang on these last digits.
pub fn apply(m: M3, [x, y, z]: V3) -> V3 {
    m.map(|[a, b, c]| c.mul_add(z, a.mul_add(x, b * y)))
}

/// `a @ b`, rounded as BLAS does it for numpy.
pub fn mul(a: M3, b: M3) -> M3 {
    let columns = transpose(b);
    a.map(|[a0, a1, a2]| columns.map(|[b0, b1, b2]| a2.mul_add(b2, a1.mul_add(b1, a0 * b0))))
}

/// The matrix whose columns are these.
pub fn columns(x: V3, y: V3, z: V3) -> M3 {
    transpose([x, y, z])
}

/// Axis times angle -> matrix; an angle below `floor` is divided by `floor` instead.
pub fn rotation(r: V3, floor: f64) -> M3 {
    let t = norm(r);
    let [x, y, z] = r.map(|v| v / maximum(t, floor));
    let m = [[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]];
    let square = mul(m, m);
    let (sin, cos) = t.sin_cos();
    let mut out = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for ((row, m), square) in out.iter_mut().zip(m).zip(square) {
        for ((out, m), square) in row.iter_mut().zip(m).zip(square) {
            *out += sin * m + (1.0 - cos) * square;
        }
    }
    out
}

/// `np.interp` of one place; `xp` does not fall and is as long as `fp`, and neither is empty.
pub fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    interp_by(x, xp, |i| fp.get(i).copied().unwrap_or(f64::NAN))
}

/// ... where the values are asked for by their place.
pub fn interp_by(x: f64, xp: &[f64], fp: impl Fn(usize) -> f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    let after = xp.partition_point(|at| *at <= x);
    if after == 0 {
        return fp(0);
    }
    let j = after.saturating_sub(1);
    let (Some(&a), fa) = (xp.get(j), fp(j)) else { return f64::NAN };
    let Some(&b) = xp.get(after) else { return fa };
    if a == x {
        return fa;
    }
    let fb = fp(after);
    let slope = (fb - fa) / (b - a);
    let out = slope * (x - a) + fa;
    if !out.is_nan() {
        return out;
    }
    let out = slope * (x - b) + fb;
    if out.is_nan() && fa == fb { fa } else { out }
}

/// `np.pad(v, r, mode="edge")`; there is no edge of nothing.
pub fn pad_edge<T: Copy>(v: &[T], r: usize) -> Result<Vec<T>, Fault> {
    let (&first, &last) = (v.first().ok_or(Fault::Value)?, v.last().ok_or(Fault::Value)?);
    let mut out = Vec::with_capacity(v.len().saturating_add(r.saturating_mul(2)));
    out.extend(std::iter::repeat_n(first, r));
    out.extend_from_slice(v);
    out.extend(std::iter::repeat_n(last, r));
    Ok(out)
}

/// `np.convolve(v, w, "valid")` where `w` is not the longer one.
pub fn convolve_valid(v: &[f64], w: &[f64]) -> Vec<f64> {
    v.windows(w.len().max(1)).map(|part| part.iter().zip(w.iter().rev()).fold(0.0, |sum, (a, b)| sum + a * b)).collect()
}

/// A bell of `frames` to each side, three of them far, that adds up to 1.
pub fn bell(frames: f64) -> Result<Vec<f64>, Fault> {
    let reach =
        num::trunc((frames * 3.0).ceil()).map_err(|e| if matches!(e, num::NumError::Value) { Fault::Value } else { Fault::Overflow })?;
    let reach = i32::try_from(reach).ok().filter(|reach| *reach < 1_000_000).ok_or(Fault::Overflow)?;
    let mut w: Vec<f64> = (reach.saturating_neg()..=reach)
        .map(|i| {
            let far = f64::from(i) / frames;
            (-0.5 * (far * far)).exp()
        })
        .collect();
    let whole = sum(&w);
    w.iter_mut().for_each(|w| *w /= whole);
    Ok(w)
}

/// A column laid under a bell, its ends held.
pub fn blur(v: &[f64], w: &[f64]) -> Result<Vec<f64>, Fault> {
    Ok(convolve_valid(&pad_edge(v, w.len() >> 1)?, w))
}

/// One column of rows.
pub fn column<const N: usize>(rows: &[[f64; N]], c: usize) -> Vec<f64> {
    rows.iter().map(|row| row.get(c).copied().unwrap_or(f64::NAN)).collect()
}

/// Every column by itself, as `np.apply_along_axis(.., 0, ..)`.
pub fn by_column<const N: usize>(rows: &[[f64; N]], f: impl Fn(&[f64]) -> Result<Vec<f64>, Fault>) -> Result<Vec<[f64; N]>, Fault> {
    let mut out = vec![[0.0; N]; rows.len()];
    for c in 0..N {
        let new = f(&column(rows, c))?;
        for (row, v) in out.iter_mut().zip(new) {
            row.iter_mut().skip(c).take(1).for_each(|x| *x = v);
        }
    }
    Ok(out)
}

/// `np.hanning(m)`.
pub fn hanning(m: usize) -> Vec<f64> {
    if m == 1 {
        return vec![1.0];
    }
    let top = m.saturating_sub(1) as f64;
    (0..m).map(|i| 0.5 + 0.5 * (PI * (2.0 * i as f64 - top) / top).cos()).collect()
}

/// `np.gradient` of a column with steps of `dx`.
pub fn gradient(v: &[f64], dx: f64) -> Result<Vec<f64>, Fault> {
    let ([a, b, ..], [.., y, z]) = (v, v) else { return Err(Fault::Value) };
    let mut out = Vec::with_capacity(v.len());
    out.push((b - a) / dx);
    out.extend(v.iter().zip(v.iter().skip(2)).map(|(before, after)| (after - before) / (2.0 * dx)));
    out.push((z - y) / dx);
    Ok(out)
}

/// `np.unwrap` of angles: nobody turns by more than half a turn from one to the next.
pub fn unwrap(angles: &[f64]) -> Vec<f64> {
    unwrap_by(angles, 2.0 * PI)
}

/// ... of angles of which a whole turn is `period`.
pub fn unwrap_by(angles: &[f64], period: f64) -> Vec<f64> {
    let half = period / 2.0;
    let mut turned = 0.0;
    let mut before = None;
    angles
        .iter()
        .map(|&angle| {
            if let Some(last) = before.replace(angle) {
                let step: f64 = angle - last;
                let mut small = num::float_divmod(step + half, period).1 - half;
                if small == -half && step > 0.0 {
                    small = half;
                }
                if step.abs() >= half || step.is_nan() {
                    turned += small - step;
                }
            }
            angle + turned
        })
        .collect()
}

/// `np.searchsorted` of one value, on either side: a NaN comes after everything.
pub fn place_of(at: &[f64], x: f64, right: bool) -> usize {
    let less = |a: f64, b: f64| a < b || (b.is_nan() && !a.is_nan());
    at.partition_point(|&a| if right { !less(x, a) } else { less(a, x) })
}

/// `np.argmax`: the first of the largest, and a NaN is larger than everything; `None` of nothing.
pub fn argmax(v: &[f64]) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, &x) in v.iter().enumerate() {
        if best.is_none_or(|(_, high)| x > high || (x.is_nan() && !high.is_nan())) {
            best = Some((i, x));
        }
    }
    best.map(|(i, _)| i)
}

/// `np.convolve(v, w, "same")`: as long as the longer of the two.
pub fn convolve_same(v: &[f64], w: &[f64]) -> Result<Vec<f64>, Fault> {
    let (long, short) = if v.len() >= w.len() { (v, w) } else { (w, v) };
    let last = short.len().checked_sub(1).ok_or(Fault::Value)?;
    let from = last >> 1;
    Ok((from..from.saturating_add(long.len()))
        .map(|n| {
            let first = n.saturating_sub(last);
            let part = long.get(first..long.len().min(n.saturating_add(1))).unwrap_or(&[]);
            part.iter().zip(short.iter().rev().skip(last.saturating_sub(n.saturating_sub(first)))).fold(0.0, |sum, (a, b)| sum + a * b)
        })
        .collect())
}
