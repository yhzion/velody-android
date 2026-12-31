//! `cv2.cvtColor` to grey and to hue, saturation and value; how sharp a picture is.

use super::{Bgr, Gray, Image, mirrored};
use crate::py::num::to_f32;
use crate::series::pairwise;
use std::sync::LazyLock;

/// `COLOR_BGR2GRAY`.
#[must_use]
pub fn gray(picture: &Bgr) -> Gray {
    let light = |&[b, g, r]: &[u8; 3]| {
        let sum =
            u32::from(b).wrapping_mul(3735).wrapping_add(u32::from(g).wrapping_mul(19235)).wrapping_add(u32::from(r).wrapping_mul(9798));
        u8::try_from(sum.wrapping_add(1 << 14) >> 15).unwrap_or(u8::MAX)
    };
    Image { wide: picture.wide, high: picture.high, bytes: picture.bytes.as_chunks().0.iter().map(light).collect() }
}

/// What a share of the hue and of the saturation is worth in 4096ths, for every span and every value.
static SHARES: LazyLock<[[i32; 256]; 2]> = LazyLock::new(|| {
    let share = |of: f64, by: usize| if by == 0 { 0 } else { super::whole(to_f32(of * 4096.0 / by as f64)) };
    [std::array::from_fn(|span| share(180.0, span.wrapping_mul(6))), std::array::from_fn(|value| share(255.0, value))]
});

/// `COLOR_BGR2HSV` of one pixel; the hue goes to 180.
fn hsv([b, g, r]: [u8; 3], [hues, depths]: &[[i32; 256]; 2]) -> [u8; 3] {
    let value = b.max(g).max(r);
    let (b, g, r, v) = (i32::from(b), i32::from(g), i32::from(r), i32::from(value));
    let span = v.wrapping_sub(b.min(g).min(r));
    let share = |of: &[i32; 256], by: i32| usize::try_from(by).ok().and_then(|by| of.get(by)).copied().unwrap_or(0);
    let rounded = |x: i32| x.wrapping_add(1 << 11) >> 12;
    let turn = if v == r {
        g.wrapping_sub(b)
    } else if v == g {
        b.wrapping_sub(r).wrapping_add(span.wrapping_mul(2))
    } else {
        r.wrapping_sub(g).wrapping_add(span.wrapping_mul(4))
    };
    let hue = rounded(turn.wrapping_mul(share(hues, span)));
    let hue = if hue < 0 { hue.wrapping_add(180) } else { hue };
    let deep = rounded(span.wrapping_mul(share(depths, v)));
    [u8::try_from(hue).unwrap_or(u8::MAX), u8::try_from(deep).unwrap_or(u8::MAX), value]
}

/// `cv2.calcHist` of hue, saturation and value in 8, 4 and 6 even steps.
#[must_use]
pub fn histogram<'a>(pixels: impl Iterator<Item = &'a [u8; 3]>) -> [f32; 192] {
    let mut out = [0.0_f32; 192];
    let shares = &*SHARES;
    for &pixel in pixels {
        let [h, s, v] = hsv(pixel, shares).map(usize::from);
        let place = (h.wrapping_mul(8).div_euclid(180))
            .wrapping_mul(24)
            .wrapping_add((s >> 6).wrapping_mul(6))
            .wrapping_add(v.wrapping_mul(6) >> 8);
        if let Some(count) = out.get_mut(place) {
            *count += 1.0;
        }
    }
    out
}

/// `cv2.Laplacian(gray, cv2.CV_32F).std()`.
#[must_use]
pub fn sharpness(gray: &Gray) -> f32 {
    let mut out = Vec::with_capacity(gray.bytes.len());
    let last = isize::try_from(gray.wide).unwrap_or(isize::MAX);
    for (y, row) in (0_isize..).zip(gray.rows()) {
        let (above, below) = (gray.row(mirrored(y.saturating_sub(1), gray.high)), gray.row(mirrored(y.saturating_add(1), gray.high)));
        let at = |x: isize| row.get(mirrored(x, gray.wide)).map_or(0.0, |&[v]| f32::from(v));
        for ((x, [up]), [down]) in (0..last).zip(above).zip(below) {
            out.push(at(x.saturating_sub(1)) + at(x.saturating_add(1)) + f32::from(*up) + f32::from(*down) - 4.0 * at(x));
        }
    }
    let count = out.len() as f32;
    let mean = pairwise(&out, |a, b| a + b) / count;
    for v in &mut out {
        *v = (*v - mean) * (*v - mean);
    }
    (pairwise(&out, |a, b| a + b) / count).sqrt()
}
