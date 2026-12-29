//! `scipy.signal.resample_poly(x, up, down)` of float32 samples with its default window (Kaiser, 5.0), number for number.

use std::f64::consts::PI;

use velody_logic::py::num::to_f32;

/// The largest rate ratio a filter is made for (its length is 20 times this): no recording comes near, and SciPy would
/// ask for gigabytes.
const RATIO: u32 = 400_000;

/// NumPy's pairwise sum, in the precision of the values.
pub(crate) fn pairwise<T: Copy + Default>(values: &[T], add: impl Fn(T, T) -> T + Copy) -> T {
    let count = values.len();
    if count <= 128 {
        let (blocks, tail) = values.as_chunks::<8>();
        let Some((first, rest)) = blocks.split_first() else {
            return tail.iter().copied().fold(T::default(), add);
        };
        let mut lanes = *first;
        for block in rest {
            for (lane, value) in lanes.iter_mut().zip(block) {
                *lane = add(*lane, *value);
            }
        }
        let [a, b, c, d, e, f, g, h] = lanes;
        let left = add(add(a, b), add(c, d));
        let right = add(add(e, f), add(g, h));
        return tail.iter().copied().fold(add(left, right), add);
    }
    let half = count.div_euclid(2);
    let (left, right) = values.split_at(half.saturating_sub(half % 8));
    add(pairwise(left, add), pairwise(right, add))
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a.rem_euclid(b)) }
}

/// The modified Bessel function of order 0; every term is positive, so the series is as good as its last bit.
fn bessel(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let (mut sum, mut term, mut k) = (1.0, 1.0, 0.0);
    while term > sum * 1e-18 {
        k += 1.0;
        term *= quarter / (k * k);
        sum += term;
    }
    sum
}

/// `firwin(2 * half + 1, 1 / ratio, window=('kaiser', 5.0))`, as float32 and times `gain`.
fn filter(half: usize, ratio: u32, gain: f32) -> Vec<f32> {
    let cutoff = 1.0 / f64::from(ratio);
    let taps = half.saturating_mul(2).saturating_add(1);
    let alpha = half as f64;
    let norm = bessel(5.0);
    let mut h: Vec<f64> = (0..taps)
        .map(|n| {
            let m = n as f64 - alpha;
            let y = PI * if cutoff * m == 0.0 { 1.0e-20 } else { cutoff * m };
            let sinc = y.sin() / y;
            let window = bessel(5.0 * (1.0 - (m / alpha) * (m / alpha)).sqrt()) / norm;
            cutoff * sinc * window
        })
        .collect();
    let sum = pairwise(&h, |a, b| a + b);
    for value in &mut h {
        *value /= sum;
    }
    h.into_iter().map(|value| to_f32(value) * gain).collect()
}

/// `x` brought from `down` to `up` samples a second (`resample_poly(x, up // g, down // g)` with `up` the wanted rate), of
/// which at most `room` samples are reckoned.
///
/// # Errors
/// What SciPy says of rates it cannot take.
pub fn poly(x: &[f32], down: u32, up: u32, room: usize) -> Result<Vec<f32>, String> {
    if up == 0 || down == 0 {
        return Err("up and down must be >= 1".to_owned());
    }
    let shared = gcd(down, up);
    let (up, down) = (up.div_euclid(shared), down.div_euclid(shared));
    if up == 1 && down == 1 {
        return Ok(x.iter().copied().take(room).collect());
    }
    let ratio = up.max(down);
    if ratio > RATIO {
        return Err("this sample rate is not supported".to_owned());
    }
    let half = (ratio as usize).saturating_mul(10);
    let h = filter(half, ratio, up as f32);
    let (up, down) = (up as usize, down as usize);
    let too_long = "the recording is too long to resample";
    let out = x.len().checked_mul(up).ok_or(too_long)?.div_ceil(down).min(room);
    let mut samples = Vec::with_capacity(out);
    for n in 0..out {
        // SciPy removes exactly (half + pre_pad) / down samples, so sample zero is at the filter centre.
        let place = n.checked_mul(down).and_then(|offset| offset.checked_add(half)).ok_or(too_long)?;
        let first = place.saturating_sub(h.len().saturating_sub(1)).div_ceil(up);
        let end = place.div_euclid(up).saturating_add(1).min(x.len());
        let mut sum = 0.0_f32;
        for (at, value) in x.iter().enumerate().take(end).skip(first) {
            let tap = place.saturating_sub(at.saturating_mul(up));
            sum += *value * h.get(tap).ok_or("invalid filter offset")?;
        }
        samples.push(sum);
    }
    Ok(samples)
}
