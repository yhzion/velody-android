//! `over` sums inverse transforms, not spectra. The distinction decides which lag wins at a plateau.

use super::{Fault, Fft, Table, dot, narrow};

type Bin = (f32, f32);

fn turn((x, y): Bin, (cos, sin): Bin) -> Bin {
    (x * cos - y * sin, x * sin + y * cos)
}

/// NumPy's real inverse uses a radix-2 pass for an odd exponent, then radix-4 passes. Split the
/// frequencies before multiplying by the roots of unity. Leave the result in bit-reversed order.
fn inverse(fft: &Fft, spectrum: &mut [Bin]) {
    let roots = fft.turns.iter().map(|&(cos, sin)| (narrow(cos), narrow(-sin)));
    let mut size = fft.size;
    let mut stride = 1;
    if size.trailing_zeros() & 1 != 0 {
        size >>= 1;
        stride = 2;
        let (left, right) = spectrum.split_at_mut(size);
        for ((a, b), w) in left.iter_mut().zip(right).zip(roots.clone()) {
            let difference = (a.0 - b.0, a.1 - b.1);
            *a = (a.0 + b.0, a.1 + b.1);
            *b = turn(difference, w);
        }
    }
    while size >= 4 {
        let quarter = size >> 2;
        let w1 = roots.clone().step_by(stride);
        let w2 = roots.clone().step_by(stride << 1);
        // Only the third power can need a root past the half turn.
        let w3 = roots.clone().chain(roots.clone().map(|(x, y)| (-x, -y))).step_by(stride.saturating_mul(3));
        let turns = w1.zip(w2).zip(w3);
        for block in spectrum.chunks_exact_mut(size) {
            let (ab, cd) = block.split_at_mut(size >> 1);
            let (a, b) = ab.split_at_mut(quarter);
            let (c, d) = cd.split_at_mut(quarter);
            let groups = a.iter_mut().zip(b).zip(c.iter_mut().zip(d));
            for (((a, b), (c, d)), ((w1, w2), w3)) in groups.zip(turns.clone()) {
                let even = (a.0 + c.0, a.1 + c.1);
                let odd = (b.0 + d.0, b.1 + d.1);
                let x = (a.0 - c.0, a.1 - c.1);
                let y = (d.1 - b.1, b.0 - d.0);
                // Low bits in reverse order: 0, 2, 1, 3.
                *a = (even.0 + odd.0, even.1 + odd.1);
                *b = turn((even.0 - odd.0, even.1 - odd.1), w2);
                *c = turn((x.0 + y.0, x.1 + y.1), w1);
                *d = turn((x.0 - y.0, x.1 - y.1), w3);
            }
        }
        size = quarter;
        stride <<= 2;
    }
}

pub(super) fn peak(fft: &Fft, a: &Table<f32>, b: &Table<f32>) -> Result<(usize, f64), Fault> {
    let mut work = Vec::with_capacity(fft.size);
    let mut spectrum = vec![(0.0, 0.0); fft.size];
    let mut correlation = vec![0.0_f32; fft.size];
    let scale = fft.size as f32;
    for k in 0..a.width {
        // NumPy 2.3.5 resolves rfft(float32, scale=1) in double precision, stored as complex64.
        // Its complex product fuses the real part of the left operand with the second product.
        let (positive, negative) = spectrum.split_at_mut((fft.size >> 1).saturating_add(1));
        fft.forward_into(a.column(k).map(f64::from), &mut work);
        for (bin, &(x, y)) in positive.iter_mut().zip(&work) {
            *bin = (narrow(x), narrow(y));
        }
        fft.forward_into(b.column(k).map(f64::from), &mut work);
        for (bin, &(x, y)) in positive.iter_mut().zip(&work) {
            let (re, im) = *bin;
            let (x, y) = (narrow(x), narrow(y));
            *bin = (re.mul_add(x, im * y), (-re).mul_add(y, im * x));
        }
        for (bin, &(x, y)) in negative.iter_mut().rev().zip(positive.iter().skip(1)) {
            *bin = (x, -y);
        }
        inverse(fft, &mut spectrum);
        for (sum, &(real, _)) in correlation.iter_mut().zip(&spectrum) {
            *sum += real / scale;
        }
    }
    // All bands have the same permutation. Put the lags in order once, before the first-maximum search.
    fft.bit_reverse(&mut correlation);
    let (i, high) = correlation
        .into_iter()
        .enumerate()
        .reduce(|best, next| if next.1 > best.1 || (next.1.is_nan() && !best.1.is_nan()) { next } else { best })
        .ok_or(Fault::Value)?;
    Ok((i, f64::from(high / (dot::norm(&a.data) * dot::norm(&b.data) + 1e-9))))
}
