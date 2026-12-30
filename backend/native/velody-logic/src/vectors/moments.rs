//! Per-region colour-model moments, from `tools/stage/vectors/regions.py`:
//! `moments`, `model` and `error`, in the same arithmetic order.

/// Pixels squared: below this extent a region is one colour, not a gradient.
const SPREAD: f64 = 60.0;

/// Per region the sums behind its colour model: count, x, y, xx, xy, yy, c(3), xc(3), yc(3), cc.
/// `regions` and `lab` are row-major, `width` pixels per row.
pub fn moments(width: usize, regions: &[usize], n: usize, lab: &[[f32; 3]]) -> Option<Vec<[f64; 16]>> {
    if width == 0 || regions.len() != lab.len() || regions.len().checked_rem(width) != Some(0) || n > regions.len() {
        return None;
    }
    let mut out = vec![[0.0; 16]; n];
    for (y, (region_row, colour_row)) in regions.chunks_exact(width).zip(lab.chunks_exact(width)).enumerate() {
        for (x, (&label, colour)) in region_row.iter().zip(colour_row.iter()).enumerate() {
            let row = out.get_mut(label)?;
            row[0] += 1.0;
            row[1] += x as f64;
            row[2] += y as f64;
            row[3] += x.checked_mul(x)? as f64;
            row[4] += x.checked_mul(y)? as f64;
            row[5] += y.checked_mul(y)? as f64;
            for (k, &c) in colour.iter().enumerate() {
                *row.get_mut(k.checked_add(6)?)? += f64::from(c);
                *row.get_mut(k.checked_add(9)?)? += x as f64 * f64::from(c);
                *row.get_mut(k.checked_add(12)?)? += y as f64 * f64::from(c);
                row[15] += f64::from(c * c);
            }
        }
    }
    Some(out)
}

/// Centre, mean colour, slope along x and y, and the squared error that remains.
/// The output is twelve numbers: centre (2), mean colour (3), x slopes (3), y slopes (3), residual (1).
pub fn model(r: &[f64; 16]) -> Option<[f64; 12]> {
    let [w, sum_x, sum_y, sum_xx, sum_xy, sum_yy, c0, c1, c2, xc0, xc1, xc2, yc0, yc1, yc2, sum_cc] = *r;
    if !w.is_finite() || w <= 0.0 {
        return None;
    }
    let cx = sum_x / w;
    let cy = sum_y / w;
    let xx = sum_xx - w * cx * cx + SPREAD * w;
    let xy = sum_xy - w * cx * cy;
    let yy = sum_yy - w * cy * cy + SPREAD * w;
    let det = xx * yy - xy * xy;
    if !det.is_finite() || det == 0.0 {
        return None;
    }
    let mut out = [0.0; 12];
    out[0] = cx;
    out[1] = cy;
    let mut left = sum_cc;
    for (k, (c_sum, xc_sum, yc_sum)) in [(c0, xc0, yc0), (c1, xc1, yc1), (c2, xc2, yc2)].into_iter().enumerate() {
        let c = c_sum / w;
        let bx = xc_sum - w * cx * c;
        let by = yc_sum - w * cy * c;
        let sx = (yy * bx - xy * by) / det;
        let sy = (xx * by - xy * bx) / det;
        *out.get_mut(k.checked_add(2)?)? = c;
        *out.get_mut(k.checked_add(5)?)? = sx;
        *out.get_mut(k.checked_add(8)?)? = sy;
        left -= w * c * c + sx * bx + sy * by;
    }
    out[11] = crate::series::py_max(left, 0.0);
    Some(out)
}

/// What remains when both are carried by one colour model.
pub fn error(p: &[f64; 16], q: &[f64; 16]) -> Option<f64> {
    let mut sums = *p;
    for (a, b) in sums.iter_mut().zip(q) {
        *a += b;
    }
    let [w, x, y, x2, xy, y2, c0, c1, c2, xc0, xc1, xc2, yc0, yc1, yc2, mut left] = sums;
    if !w.is_finite() || w <= 0.0 {
        return None;
    }
    let cx = x / w;
    let cy = y / w;
    let xx = x2 - w * cx * cx + SPREAD * w;
    let xy = xy - w * cx * cy;
    let yy = y2 - w * cy * cy + SPREAD * w;
    let det = xx * yy - xy * xy;
    if !det.is_finite() || det == 0.0 {
        return None;
    }
    // The combined error divides once, unlike the two separate slopes of `model`.
    for (c_sum, xc_sum, yc_sum) in [(c0, xc0, yc0), (c1, xc1, yc1), (c2, xc2, yc2)] {
        let c = c_sum / w;
        let bx = xc_sum - w * cx * c;
        let by = yc_sum - w * cy * c;
        left -= w * c * c + ((yy * bx - xy * by) * bx + (xx * by - xy * bx) * by) / det;
    }
    Some(crate::series::py_max(left, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_singleton_pixel() {
        assert_eq!(
            moments(1, &[0], 1, &[[10.0, 20.0, 30.0]]),
            Some(vec![[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1400.0]])
        );
    }

    #[test]
    fn moments_two_pixels_one_region() {
        assert_eq!(
            moments(2, &[0, 0], 1, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]),
            Some(vec![[2.0, 1.0, 0.0, 1.0, 0.0, 0.0, 5.0, 7.0, 9.0, 4.0, 5.0, 6.0, 0.0, 0.0, 0.0, 91.0]])
        );
    }

    #[test]
    fn model_singleton_and_uniform_are_flat() {
        let single = moments(1, &[0], 1, &[[10.0, 20.0, 30.0]]).unwrap();
        assert_eq!(model(&single[0]), Some([0.0, 0.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]));
        let uniform = moments(2, &[0, 0, 0, 0], 1, &[[3.0, 6.0, 9.0]; 4]).unwrap();
        assert_eq!(model(&uniform[0]), Some([0.5, 0.5, 3.0, 6.0, 9.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]));
    }

    #[test]
    fn model_and_error_reject_zero_weight() {
        assert_eq!(model(&[0.0; 16]), None);
        assert_eq!(error(&[0.0; 16], &[0.0; 16]), None);
    }

    #[test]
    fn error_two_singletons_keeps_colour_gap() {
        let p = moments(1, &[0], 1, &[[5.0, 5.0, 5.0]]).unwrap();
        let q = moments(1, &[0], 1, &[[7.0, 7.0, 7.0]]).unwrap();
        assert_eq!(error(&p[0], &q[0]), Some(6.0));
    }

    #[test]
    fn moments_reject_bad_shapes_labels_and_huge_n() {
        assert_eq!(moments(0, &[], 0, &[]), None);
        assert_eq!(moments(2, &[0], 1, &[[1.0, 2.0, 3.0]]), None);
        assert_eq!(moments(1, &[1], 1, &[[1.0, 2.0, 3.0]]), None);
        assert_eq!(moments(1, &[0], 100, &[[1.0, 2.0, 3.0]]), None);
    }
}
