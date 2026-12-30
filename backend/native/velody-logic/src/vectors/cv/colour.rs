//! Lab colours and the small filters on them, rounded where OpenCV rounds: `float32` with fused sums.

use crate::py::num;
use crate::vectors::hands;
use std::fmt::Write;
use std::sync::LazyLock;

pub type Pixel = [f32; 3];

/// Linear sRGB to XYZ under D65, by row, and the white point the rows are divided by.
const XYZ: [[f64; 3]; 3] = [[0.412453, 0.357580, 0.180423], [0.212671, 0.715160, 0.072169], [0.019334, 0.119193, 0.950227]];
const RGB: [[f64; 3]; 3] = [[3.240479, -1.53715, -0.498535], [-0.969256, 1.875991, 0.041556], [0.055648, -0.204043, 1.057311]];
const WHITE: [f64; 3] = [0.950456, 1.0, 1.088754];

/// The table between which OpenCV interpolates has this many steps along red, green and blue.
const STEPS: usize = 33;

/// The cube root of `cv::cbrt`: a quotient of polynomials whose last bits are cut off.
fn root(v: f32) -> f32 {
    let (mut m, mut size) = (f64::from(v), 1.0);
    while m < 0.125 {
        (m, size) = (m * 8.0, size / 2.0);
    }
    while m >= 1.0 {
        (m, size) = (m / 8.0, size * 2.0);
    }
    let over = (((45.254_833_975_680_3 * m + 192.279_836_835_506_1) * m + 119.165_482_428_558_17) * m + 13.432_501_390_862_4) * m
        + 0.163_616_122_658_575_43;
    let under =
        (((14.808_840_932_191_346 * m + 151.971_405_104_443_57) * m + 168.525_441_410_156_84) * m + 33.990_594_135_021_56) * m + 1.0;
    num::to_f32(f64::from_bits((over / under * size).to_bits() & !0x1FFF_FFFF))
}

/// `cv::RGB2Lab_f`'s table, blue slowest: L, a and b in 1/16384 of their range.
static TABLE: LazyLock<Vec<[i16; 3]>> = LazyLock::new(|| {
    let grid = || (0..STEPS).map(|k| k as f64 / 32.0);
    let linear = |v: f64| num::to_f32(if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    let mut rows = [[0.0_f32; 3]; 3];
    for ((row, from), white) in rows.iter_mut().zip(XYZ).zip(WHITE) {
        *row = from.map(|share| num::to_f32(share / white));
    }
    let least = 216.0_f32 / 24389.0;
    let curve = |v: f32| if v > least { root(v) } else { v.mul_add(841.0 / 108.0, 16.0 / 116.0) };
    let whole = |v: f32| num::to_i16(v.round_ties_even());
    let mut table = Vec::with_capacity(STEPS * STEPS * STEPS);
    for b in grid().map(linear) {
        for g in grid().map(linear) {
            for r in grid().map(linear) {
                let [x, y, z] = rows.map(|[cr, cg, cb]| (g * cg + b * cb) + r * cr);
                let (fx, fy, fz) = (curve(x), curve(y), curve(z));
                let l = if y > least { 116.0 * fy - 16.0 } else { y * (24389.0 / 27.0) };
                let (a, b) = (500.0 * (fx - fy), 200.0 * (fy - fz));
                table.push([16384.0 * l / 100.0, 16384.0 * (a + 128.0) / 256.0, 16384.0 * (b + 128.0) / 256.0].map(whole));
            }
        }
    }
    table
});

/// `cv2.cvtColor(rgb.astype(np.float32) / 255, cv2.COLOR_RGB2Lab)`.
pub fn lab(rgb: &[[u8; 3]]) -> Vec<Pixel> {
    // For every byte the two steps around it, as distances in the table, and their shares of 16.
    let around = |stride: usize| -> Vec<[(usize, f64); 2]> {
        let near = |v: u8| {
            let at = num::to_i16((f32::from(v) / 255.0 * 16384.0).round_ties_even());
            let (step, part) = (usize::try_from(at >> 9).unwrap_or(0), f64::from((at >> 5) & 15));
            let next = step.saturating_add(1).min(STEPS - 1);
            [(step.saturating_mul(stride), 16.0 - part), (next.saturating_mul(stride), part)]
        };
        (0..=u8::MAX).map(near).collect()
    };
    let (red, green, blue) = (around(1), around(STEPS), around(STEPS * STEPS));
    let near = |steps: &[[(usize, f64); 2]], v: u8| steps.get(usize::from(v)).copied().unwrap_or_default();
    let table = TABLE.as_slice();
    let mixed = |&[r, g, b]: &[u8; 3]| {
        let mut sums = [2048.0; 3];
        for (b, of_b) in near(&blue, b) {
            for (g, of_g) in near(&green, g) {
                for (r, of_r) in near(&red, r) {
                    let cell = table.get(b.saturating_add(g).saturating_add(r)).copied().unwrap_or_default();
                    sums.iter_mut().zip(cell).for_each(|(sum, v)| *sum += of_b * of_g * of_r * f64::from(v));
                }
            }
        }
        let [l, a, b] = sums.map(|sum| num::to_f32((sum / 4096.0).floor()) / 16384.0);
        [l * 100.0, a * 256.0 - 128.0, b * 256.0 - 128.0]
    };
    let mut out = vec![[0.0; 3]; rgb.len()];
    hands::rows(1, &mut out, |first, out| out.iter_mut().zip(rgb.iter().skip(first)).for_each(|(out, rgb)| *out = mixed(rgb)));
    out
}

/// The pieces of the cubic spline through sRGB's curve at 0/1024 to 1024/1024.
static GAMMA: LazyLock<Vec<[f32; 4]>> = LazyLock::new(|| {
    let curve = |k: u16| {
        let v = f64::from(k) / 1024.0;
        num::to_f32(if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 })
    };
    let mut pieces: Vec<[f32; 4]> = vec![[0.0; 4]];
    let (mut l, mut m) = (0.0_f32, 0.0_f32);
    for k in 1..1024 {
        let t = (curve(k + 1) - curve(k) * 2.0 + curve(k - 1)) * 3.0;
        let next = 1.0 / (4.0 - l);
        (l, m) = (next, (t - m) * next);
        pieces.push([l, m, 0.0, 0.0]);
    }
    let mut after = 0.0_f32;
    for (k, piece) in (0..1024).zip(&mut pieces).rev() {
        let [l, m, ..] = *piece;
        let c = m - l * after;
        let b = curve(k + 1) - curve(k) - (after + c * 2.0) / 3.0;
        *piece = [curve(k), b, c, (after - c) / 3.0];
        after = c;
    }
    pieces
});

/// `cv2.cvtColor` of one `float32` pixel with `COLOR_Lab2RGB`.
pub fn rgb([l, a, b]: Pixel) -> Pixel {
    let (y, fy) = if l <= 8.0 {
        let y = l / 903.3;
        (y, 7.787 * y + 16.0 / 116.0)
    } else {
        let fy = (l + 16.0) / 116.0;
        (fy * fy * fy, fy)
    };
    let [x, z] = [a / 500.0 + fy, fy - b / 200.0].map(|f| if f <= 6.0 / 29.0 { (f - 16.0 / 116.0) / 7.787 } else { f * f * f });
    RGB.map(|row| {
        let [cx, cy, cz] = [row[0] * WHITE[0], row[1], row[2] * WHITE[2]].map(num::to_f32);
        let at = (cx * x + cy * y + cz * z).clamp(0.0, 1.0) * 1024.0;
        let step = usize::try_from(num::to_i16(at)).unwrap_or(0).min(1023);
        let [p, q, r, s] = GAMMA.get(step).copied().unwrap_or_default();
        let part = at - step as f32;
        ((s * part + r) * part + q) * part + p
    })
}

/// The colour as it stands in the drawing.
pub fn shade([l, a, b]: [f64; 3]) -> String {
    let lab = [l.clamp(0.0, 100.0), a.clamp(-127.0, 127.0), b.clamp(-127.0, 127.0)].map(num::to_f32);
    let bytes = rgb(lab).map(|v| num::to_i16((v * 255.0).round_ties_even().clamp(0.0, 255.0)));
    let short = bytes.iter().all(|v| v % 17 == 0);
    let mut out = "#".to_owned();
    for v in bytes {
        // Writing to a `String` cannot fail.
        let _written = if short { write!(out, "{:x}", v & 15) } else { write!(out, "{v:02x}") };
    }
    out
}

/// The `N` places around each of `len` places, reflected at the ends without repeating them.
fn around<const N: usize>(len: usize) -> Vec<[usize; N]> {
    let wave = || (0..len).chain((1..len.saturating_sub(1)).rev()).cycle();
    let mut places: Vec<usize> = wave().skip(1).take(N >> 1).collect();
    places.reverse();
    places.extend(wave().take(len.saturating_add(N >> 1)));
    places.array_windows().copied().collect()
}

/// The values of an image, three for every pixel.
fn values(width: usize, image: &[Pixel]) -> Option<&[f32]> {
    (!image.is_empty() && image.len().checked_rem(width) == Some(0)).then_some(image.as_flattened())
}

/// Every value from the `N` around it in its row. `f` also learns the place of the value in the row: OpenCV works in lanes,
/// and what is left at the end of a row is rounded in another way.
fn across<const N: usize>(width: usize, image: &[f32], f: impl Fn([f32; N], usize) -> f32 + Sync) -> Vec<f32> {
    let channels = |near: [usize; N]| [0, 1, 2].map(|c| near.map(|x| x.saturating_mul(3).saturating_add(c)));
    let places: Vec<[usize; N]> = around::<N>(width).into_iter().flat_map(channels).collect();
    let mut out = vec![0.0; image.len()];
    hands::rows(places.len(), &mut out, |first, out| {
        for (row, out) in image.chunks_exact(places.len()).skip(first).zip(out.chunks_exact_mut(places.len())) {
            for (at, (out, near)) in out.iter_mut().zip(&places).enumerate() {
                *out = f(near.map(|k| row.get(k).copied().unwrap_or_default()), at);
            }
        }
    });
    out
}

/// Every value from the `N` around it in its column.
fn down<const N: usize>(width: usize, image: &[f32], f: impl Fn([f32; N], usize) -> f32 + Sync) -> Vec<f32> {
    let values = width.saturating_mul(3);
    let rows: Vec<&[f32]> = image.chunks_exact(values).collect();
    let places = around::<N>(rows.len());
    let mut out = vec![0.0; image.len()];
    hands::rows(values, &mut out, |first, out| {
        for (near, out) in places.iter().skip(first).zip(out.chunks_exact_mut(values)) {
            let near = near.map(|y| rows.get(y).copied().unwrap_or_default());
            for (at, out) in out.iter_mut().enumerate() {
                *out = f(near.map(|row| row.get(at).copied().unwrap_or_default()), at);
            }
        }
    });
    out
}

/// `a * k + c` rounded once. `f32::mul_add` does the same, but is a slow call where the target has no such instruction.
fn fused(a: f32, k: f32, c: f32) -> f32 {
    let sum = f64::from(a) * f64::from(k) + f64::from(c);
    // Halfway between two `f32` the rounding to `f64` may have hidden on which side the sum lies.
    if sum.to_bits() & 0x1FFF_FFFF == 0x1000_0000 { a.mul_add(k, c) } else { num::to_f32(sum) }
}

/// `cv2.GaussianBlur(image, (0, 0), 0.6)`.
pub fn blur(width: usize, image: &[Pixel]) -> Option<Vec<Pixel>> {
    const BELL: [f32; 4] = [0.663_815, 0.165_523_75, 0.002_566_255_9, 2.473_808_5e-6];
    let [k0, k1, k2, k3] = BELL;
    let flat = values(width, image)?;
    let long = width.checked_mul(3)?;
    let (fours, eights) = (long & !3, long & !7);
    let row = |[a, b, c, d, e, f, g]: [f32; 7], at: usize| {
        let five = if at < fours {
            fused(e, k1, fused(d, k0, fused(c, k1, fused(b, k2, a * k3))))
        } else {
            a * k3 + b * k2 + c * k1 + d * k0 + e * k1
        };
        fused(g, k3, fused(f, k2, five))
    };
    let column = |[a, b, c, d, e, f, g]: [f32; 7], at: usize| {
        if at < eights {
            fused(a + g, k3, fused(b + f, k2, fused(c + e, k1, d * k0)))
        } else {
            d * k0 + (c + e) * k1 + (b + f) * k2 + (a + g) * k3
        }
    };
    // A picture of one column or one row is not blurred in that direction.
    let wide = if width == 1 { flat.to_vec() } else { across(width, flat, row) };
    let out = if image.len() == width { wide } else { down(width, &wide, column) };
    Some(out.as_chunks().0.to_vec())
}

/// `cv2.Scharr` along x and along y, with `CV_32F` and a scale of 1/32: three values for every pixel.
pub fn slopes(width: usize, image: &[Pixel]) -> Option<[Vec<f32>; 2]> {
    const MIDDLE: f32 = 10.0 / 32.0;
    const SIDE: f32 = 3.0 / 32.0;
    let flat = values(width, image)?;
    let pairs = width.checked_mul(3)? & !1;
    let change = |[a, _, b]: [f32; 3], _: usize| b - a;
    let sides = |[a, b, c]: [f32; 3]| fused(a + c, SIDE, b * MIDDLE);
    let row = |near @ [a, b, c]: [f32; 3], at: usize| if at < pairs { fused(b, MIDDLE, (a + c) * SIDE) } else { sides(near) };
    let x = down(width, &across(width, flat, change), |near, _| sides(near));
    Some([x, down(width, &across(width, flat, row), change)])
}

fn sorted([a, b, c]: [f32; 3]) -> [f32; 3] {
    let (a, b) = (a.min(b), a.max(b));
    let (b, c) = (b.min(c), b.max(c));
    [a.min(b), a.max(b), c]
}

/// `cv2.medianBlur(image, 3)`: the middle of nine, the edge repeated.
pub fn median(width: usize, image: &[Pixel]) -> Option<Vec<Pixel>> {
    let long = width.checked_mul(3)?;
    let rows: Vec<&[f32]> = values(width, image)?.chunks_exact(long).collect();
    let mut out = vec![0.0; image.len().checked_mul(3)?];
    let one = |y: usize, row: &[f32], out: &mut [f32]| {
        let above = rows.get(y.saturating_sub(1)).copied().unwrap_or(row);
        let below = rows.get(y.saturating_add(1)).copied().unwrap_or(row);
        let columns: Vec<[f32; 3]> = above.iter().zip(row).zip(below).map(|((&a, &b), &c)| sorted([a, b, c])).collect();
        for (at, (&here, out)) in columns.iter().zip(out).enumerate() {
            let left = at.checked_sub(3).and_then(|k| columns.get(k)).unwrap_or(&here);
            let right = columns.get(at.saturating_add(3)).unwrap_or(&here);
            // The middle of nine lies between the largest low, the middle middle and the smallest high.
            let low = left[0].max(here[0]).max(right[0]);
            let high = left[2].min(here[2]).min(right[2]);
            *out = sorted([low, sorted([left[1], here[1], right[1]])[1], high])[1];
        }
    };
    hands::rows(long, &mut out, |first, out| {
        for ((y, row), out) in rows.iter().enumerate().skip(first).zip(out.chunks_exact_mut(long)) {
            one(y, row, out);
        }
    });
    Some(out.as_chunks().0.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_has_no_colour_and_black_and_white_are_the_ends() {
        assert_eq!(lab(&[[0; 3], [255; 3]]), [[0.0; 3], [100.0, 0.0, 0.0]]);
        assert_eq!([[0.0; 3], [100.0, 0.0, 0.0], [120.0, 0.0, 0.0]].map(shade), ["#000", "#fff", "#fff"]);
    }

    #[test]
    fn places_beyond_the_edge_are_reflected() {
        assert_eq!(around::<7>(3), [[1, 2, 1, 0, 1, 2, 1], [2, 1, 0, 1, 2, 1, 0], [1, 0, 1, 2, 1, 0, 1]]);
        assert_eq!(around::<3>(1), [[0; 3]]);
    }
}
