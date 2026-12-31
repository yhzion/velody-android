//! `cv2.resize`: bilinear in 2048ths (`INTER_LINEAR`), and by the share of each pixel (`INTER_AREA`).

use super::{Image, byte, floor, whole};

/// A line or column between two of the given picture, and their weights in 2048ths.
struct Between {
    at: usize,
    next: usize,
    near: i32,
    far: i32,
}

impl Between {
    fn new(at: isize, off: f32, size: usize) -> Self {
        let inside = |at: isize| usize::try_from(at).unwrap_or(0).min(size.saturating_sub(1));
        Self { at: inside(at), next: inside(at.saturating_add(1)), near: whole((1.0 - off) * 2048.0), far: whole(off * 2048.0) }
    }
}

/// How large a side becomes, `k` times as large.
#[must_use]
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "the side of a picture")]
pub fn side(size: usize, k: f64) -> usize {
    (size as f64 * k).round_ties_even() as usize
}

fn single(x: f64) -> (isize, f32) {
    let x = crate::py::num::to_f32(x);
    let (at, _) = floor(f64::from(x));
    (at, x - x.floor())
}

/// Columns that would lie outside take the edge alone; lines keep their two weights, both for the edge.
fn between(count: usize, scale: f64, size: usize, columns: bool) -> Vec<Between> {
    let last = isize::try_from(size).unwrap_or(isize::MAX).saturating_sub(1);
    (0..count)
        .map(|n| {
            let (at, off) = single((n as f64 + 0.5) * scale - 0.5);
            let edge = columns && (at < 0 || at >= last);
            Between::new(at, if edge { 0.0 } else { off }, size)
        })
        .collect()
}

/// What `INTER_AREA` does to a picture that grows: every pixel keeps its own place, and only the last share is blended.
fn grown(count: usize, scale: f64, size: usize, columns: bool) -> Vec<Between> {
    (0..count)
        .map(|n| {
            let (at, _) = floor(n as f64 * scale);
            let off = crate::py::num::to_f32((n as f64 + 1.0) - (at as f64 + 1.0) / scale);
            let last = isize::try_from(size).unwrap_or(isize::MAX).saturating_sub(1);
            Between::new(at, if off <= 0.0 || columns && at >= last { 0.0 } else { off - off.floor() }, size)
        })
        .collect()
}

fn line<const C: usize>(row: &[[u8; C]], columns: &[Between], out: &mut [[i32; C]]) {
    for (out, column) in out.iter_mut().zip(columns) {
        let (Some(a), Some(b)) = (row.get(column.at), row.get(column.next)) else { continue };
        for ((out, &a), &b) in out.iter_mut().zip(a).zip(b) {
            *out = i32::from(a).wrapping_mul(column.near).wrapping_add(i32::from(b).wrapping_mul(column.far)) >> 4;
        }
    }
}

fn blended<const C: usize>(from: &Image<C>, columns: &[Between], lines: &[Between]) -> Option<Image<C>> {
    let mut out = Image::filled(columns.len(), lines.len(), [0; C])?;
    let mut upper = (usize::MAX, vec![[0; C]; columns.len()]);
    let mut lower = upper.clone();
    for (out, place) in out.rows_mut().zip(lines) {
        if lower.0 == place.at {
            std::mem::swap(&mut upper, &mut lower);
        }
        for (held, wanted) in [(&mut upper, place.at), (&mut lower, place.next)] {
            if held.0 != wanted {
                held.0 = wanted;
                line(from.row(wanted), columns, &mut held.1);
            }
        }
        let numbers = upper.1.as_flattened().iter().zip(lower.1.as_flattened());
        for (out, (&a, &b)) in out.as_flattened_mut().iter_mut().zip(numbers) {
            let sum = (place.near.wrapping_mul(a) >> 16).wrapping_add(place.far.wrapping_mul(b) >> 16);
            *out = u8::try_from((sum.wrapping_add(2) >> 2).clamp(0, 255)).unwrap_or(u8::MAX);
        }
    }
    Some(out)
}

/// `cv2.resize(picture, None, fx=k, fy=k)`.
#[must_use]
pub fn linear_by<const C: usize>(from: &Image<C>, k: f64) -> Option<Image<C>> {
    let (wide, high) = (side(from.wide, k), side(from.high, k));
    blended(from, &between(wide, 1.0 / k, from.wide, true), &between(high, 1.0 / k, from.high, false))
}

/// How many pixels of the given side one of the wanted takes.
fn step(size: usize, wanted: usize) -> f64 {
    1.0 / (wanted as f64 / size as f64)
}

/// `cv2.resize(picture, (wide, high))`.
#[must_use]
pub fn linear<const C: usize>(from: &Image<C>, wide: usize, high: usize) -> Option<Image<C>> {
    blended(from, &between(wide, step(from.wide, wide), from.wide, true), &between(high, step(from.high, high), from.high, false))
}

/// What a line or column of the given picture gives to one of the smaller.
struct Share {
    to: usize,
    from: usize,
    part: f32,
}

fn shares(count: usize, scale: f64, size: usize) -> Vec<Share> {
    let mut out = Vec::new();
    let single = crate::py::num::to_f32;
    for to in 0..count {
        let begins = to as f64 * scale;
        let ends = begins + scale;
        let cell = scale.min(size as f64 - begins);
        let last = usize::try_from(floor(ends).0).unwrap_or(0).min(size.saturating_sub(1));
        let first = usize::try_from(floor(begins.ceil()).0).unwrap_or(0).min(last);
        let (before, after) = (first as f64 - begins, ends - last as f64);
        if before > 1e-3 {
            out.push(Share { to, from: first.saturating_sub(1), part: single(before / cell) });
        }
        out.extend((first..last).map(|from| Share { to, from, part: single(1.0 / cell) }));
        if after > 1e-3 {
            out.push(Share { to, from: last, part: single(after.min(1.0).min(cell) / cell) });
        }
    }
    out
}

/// The lines of the smaller picture to which `lines` give.
fn gathered<const C: usize>(from: &Image<C>, columns: &[Share], lines: &[Share], wide: usize, out: &mut [u8]) {
    let mut held = (usize::MAX, vec![[0.0_f32; C]; wide]);
    let mut sum = vec![0.0_f32; wide.saturating_mul(C)];
    for (out, lines) in out.chunks_exact_mut(wide.saturating_mul(C).max(1)).zip(lines.chunk_by(|a, b| a.to == b.to)) {
        sum.fill(0.0);
        for share in lines {
            if held.0 != share.from {
                held.0 = share.from;
                held.1.fill([0.0; C]);
                let row = from.row(share.from);
                for column in columns {
                    let (Some(to), Some(pixel)) = (held.1.get_mut(column.to), row.get(column.from)) else { continue };
                    for (to, &v) in to.iter_mut().zip(pixel) {
                        *to += f32::from(v) * column.part;
                    }
                }
            }
            for (sum, v) in sum.iter_mut().zip(held.1.as_flattened()) {
                *sum += v * share.part;
            }
        }
        for (out, &sum) in out.iter_mut().zip(&sum) {
            *out = byte(sum);
        }
    }
}

/// A picture as large as a film's is shared by eight threads, for there is one after the other.
fn shared<const C: usize>(from: &Image<C>, wide: usize, high: usize, (across, down): (f64, f64)) -> Option<Image<C>> {
    let columns = shares(wide, across, from.wide);
    let lines = shares(high, down, from.high);
    let mut out = Image::filled(wide, high, [0; C])?;
    let parts = if from.bytes.len() < 1 << 21 { 1 } else { 8 };
    let each = high.div_ceil(parts).max(1);
    let stride = wide.saturating_mul(C);
    std::thread::scope(|scope| {
        let mut lines = lines.as_slice();
        for (n, out) in out.bytes.chunks_mut(each.saturating_mul(stride)).enumerate() {
            let till = n.saturating_add(1).saturating_mul(each);
            let (these, rest) = lines.split_at(lines.partition_point(|share| share.to < till));
            lines = rest;
            let columns = &columns;
            if parts == 1 {
                gathered(from, columns, these, wide, out);
            } else {
                scope.spawn(move || gathered(from, columns, these, wide, out));
            }
        }
    });
    Some(out)
}

/// Whole pixels alone make one: their mean.
fn joined<const C: usize>(from: &Image<C>, wide: usize, high: usize, (across, down): (usize, usize)) -> Option<Image<C>> {
    let mut out = Image::filled(wide, high, [0; C])?;
    let block = across.saturating_mul(down);
    let scale = 1.0 / block as f32;
    let mut sums = vec![([0_u32; C], 0_usize); wide];
    for (y, out) in out.rows_mut().enumerate() {
        sums.fill(([0; C], 0));
        let first = y.saturating_mul(down);
        for row in (first..first.saturating_add(down)).map(|y| from.row(y)) {
            for ((sum, count), pixels) in sums.iter_mut().zip(row.chunks(across.max(1))) {
                *count = count.saturating_add(pixels.len());
                for pixel in pixels {
                    for (sum, &v) in sum.iter_mut().zip(pixel) {
                        *sum = sum.wrapping_add(u32::from(v));
                    }
                }
            }
        }
        for (out, (sum, count)) in out.iter_mut().zip(&sums) {
            for (out, &sum) in out.iter_mut().zip(sum) {
                *out = match (*count == block, block) {
                    (true, 4) if across == 2 => u8::try_from(sum.wrapping_add(2) >> 2).unwrap_or(u8::MAX),
                    (true, _) => byte(sum as f32 * scale),
                    (false, _) => byte(sum as f32 / (*count).max(1) as f32),
                };
            }
        }
    }
    Some(out)
}

fn area<const C: usize>(from: &Image<C>, wide: usize, high: usize, (across, down): (f64, f64)) -> Option<Image<C>> {
    if (wide, high) == (from.wide, from.high) {
        return Some(from.clone());
    }
    if across < 1.0 || down < 1.0 {
        return blended(from, &grown(wide, across, from.wide, true), &grown(high, down, from.high, false));
    }
    let alone = |scale: f64| {
        let whole = scale.round_ties_even();
        ((scale - whole).abs() < f64::EPSILON).then(|| side(1, whole))
    };
    match (alone(across), alone(down)) {
        (Some(across), Some(down)) => joined(from, wide, high, (across, down)),
        _ => shared(from, wide, high, (across, down)),
    }
}

/// `cv2.resize(picture, None, fx=k, fy=k, interpolation=cv2.INTER_AREA)`.
#[must_use]
pub fn area_by<const C: usize>(from: &Image<C>, k: f64) -> Option<Image<C>> {
    area(from, side(from.wide, k), side(from.high, k), (1.0 / k, 1.0 / k))
}

/// `cv2.resize(picture, (wide, high), interpolation=cv2.INTER_AREA)`.
#[must_use]
pub fn area_to<const C: usize>(from: &Image<C>, wide: usize, high: usize) -> Option<Image<C>> {
    area(from, wide, high, (step(from.wide, wide), step(from.high, high)))
}
