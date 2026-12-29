//! The two dot products where the reduction order matters, as in NumPy 2.3.5 with x86-64 OpenBLAS.

use super::narrow;

fn add<T: Copy + std::ops::Add<Output = T>, const N: usize>(mut a: [T; N], b: [T; N]) -> [T; N] {
    for (sum, v) in a.iter_mut().zip(b) {
        *sum = sum.add(v);
    }
    a
}

/// Contiguous float32 dot product used by `np.linalg.norm`. Fold four 16-wide accumulators to four
/// 8-wide ones before the last half block. The scalar remainder adds single products in double precision.
pub(super) fn norm(values: &[f32]) -> f32 {
    let (blocks, rest) = values.as_chunks::<64>();
    let mut wide = [[[0.0; 8]; 2]; 4];
    for block in blocks {
        for (sum, &v) in wide.as_flattened_mut().as_flattened_mut().iter_mut().zip(block) {
            *sum = v.mul_add(v, *sum);
        }
    }
    let mut lanes = wide.map(|[lo, hi]| add(lo, hi));
    let (half, rest) = rest.as_chunks::<32>();
    if let [block] = half {
        for (sum, &v) in lanes.as_flattened_mut().iter_mut().zip(block) {
            *sum = v.mul_add(v, *sum);
        }
    }
    let [a, b, c, d, e, f, g, h] = lanes.into_iter().fold([0.0; 8], add);
    let total = ((a + e) + (b + f)) + ((c + g) + (d + h));
    narrow(rest.iter().fold(f64::from(total), |s, &v| s + f64::from(v * v))).sqrt()
}

/// `np.convolve` takes a dot with a reversed (non-unit-stride) window. A stationary joint loses all
/// but the last bit when motion subtracts this average, then divides by a spread as small as 1e-9.
pub(super) fn window(values: &[f64], weights: &[f64]) -> f64 {
    let (blocks, rest) = values.as_chunks::<32>();
    let (coefficients, tail) = weights.as_chunks::<32>();
    let mut wide = [[[0.0; 4]; 2]; 4];
    for (x, w) in blocks.iter().zip(coefficients) {
        for (sum, (&v, &weight)) in wide.as_flattened_mut().as_flattened_mut().iter_mut().zip(x.iter().zip(w)) {
            *sum = v.mul_add(weight, *sum);
        }
    }
    let mut lanes = wide.map(|[lo, hi]| add(lo, hi));
    let (half, rest) = rest.as_chunks::<16>();
    let (coefficients, tail) = tail.as_chunks::<16>();
    if let ([x], [w]) = (half, coefficients) {
        for (sum, (&v, &weight)) in lanes.as_flattened_mut().iter_mut().zip(x.iter().zip(w)) {
            *sum = v.mul_add(weight, *sum);
        }
    }
    let [a, b, c, d] = lanes.into_iter().fold([0.0; 4], add);
    let mut total = (a + c) + (b + d);
    let (fours, rest) = rest.as_chunks::<4>();
    let (coefficients, tail) = tail.as_chunks::<4>();
    for (x, w) in fours.iter().zip(coefficients) {
        for (v, weight) in x.iter().zip(w) {
            total += v * weight;
        }
    }
    rest.iter().zip(tail).fold(total, |s, (&v, &weight)| v.mul_add(weight, s))
}
