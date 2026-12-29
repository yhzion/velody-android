//! `numpy.fft.rfft` of 400 samples: the radix 4 and 5 steps of pocketfft (BSD-3-Clause, the library inside NumPy) in its order
//! of operations. NumPy 2.5 reckons in float64 even for float32 samples and rounds the answer.

use std::f64::consts::TAU;
use velody_logic::spectrum::{Pair, backward, forward, pair, radix4, turned};

pub const LENGTH: usize = 400;

// One row per complex bin, one rotation per nonzero column of the butterfly.
fn twiddles<const COLUMNS: usize, const BINS: usize>(stride: usize) -> [[Pair; COLUMNS]; BINS] {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let angle = TAU * ((j as f64 + 1.0) * stride as f64 * (i as f64 + 1.0)) / LENGTH as f64;
            [angle.cos(), angle.sin()]
        })
    })
}

pub struct RealFft {
    five_5: [[Pair; 4]; 2],
    four_25: [[Pair; 3]; 12],
    four_100: [[Pair; 3]; 49],
}

impl Default for RealFft {
    fn default() -> Self {
        Self { five_5: twiddles(16), four_25: twiddles(4), four_100: twiddles(1) }
    }
}

impl RealFft {
    /// The transform of `data`, in pocketfft's half-complex order: `r0, r1, i1, r2, i2, ..., r200`. `work` is scratch.
    ///
    /// # Errors
    /// A stage does not fit the input or output buffer.
    pub fn run(&self, data: &mut [f64; LENGTH], work: &mut [f64; LENGTH]) -> Result<(), &'static str> {
        // Each stage reads radix columns of blocks of N numbers and writes blocks of radix rows of N numbers.
        // pocketfft runs the factors 4, 4, 5, 5 backwards, alternating the two buffers.
        radix5::<1, 80>(data, work, &[]).ok_or("invalid radix 5 input")?;
        radix5::<5, 16>(work, data, &self.five_5).ok_or("invalid radix 5 rotation")?;
        radix4::<25, 4>(data, work, &self.four_25).ok_or("invalid radix 4 rotation")?;
        radix4::<100, 1>(work, data, &self.four_100).ok_or("invalid radix 4 output")
    }
}

fn radix5<const N: usize, const BLOCKS: usize>(cc: &[f64; LENGTH], ch: &mut [f64; LENGTH], wa: &[[Pair; 4]]) -> Option<()> {
    const TR11: f64 = 0.309_016_994_374_947_4;
    const TI11: f64 = 0.951_056_516_295_153_5;
    const TR12: f64 = -0.809_016_994_374_947_4;
    const TI12: f64 = 0.587_785_252_292_473_1;
    let [a, b, c, d, e] = cc.as_chunks::<N>().0.as_chunks::<BLOCKS>().0 else { return None };
    for (k, [u, v, w, x, y]) in ch.as_chunks_mut::<N>().0.as_chunks_mut::<5>().0.iter_mut().enumerate() {
        let (a, b, c, d, e) = (a.get(k)?, b.get(k)?, c.get(k)?, d.get(k)?, e.get(k)?);
        let (cr2, ci5) = (e.first()? + b.first()?, e.first()? - b.first()?);
        let (cr3, ci4) = (d.first()? + c.first()?, d.first()? - c.first()?);
        *u.first_mut()? = a.first()? + cr2 + cr3;
        *v.last_mut()? = a.first()? + TR11 * cr2 + TR12 * cr3;
        *w.first_mut()? = TI11 * ci5 + TI12 * ci4;
        *x.last_mut()? = a.first()? + TR12 * cr2 + TR11 * cr3;
        *y.first_mut()? = TI12 * ci5 - TI11 * ci4;
        for (i, &[wb, wc, wd, we]) in wa.iter().enumerate() {
            let [re, im] = pair(a, i)?;
            let (dr2, di2) = turned(pair(b, i)?, wb);
            let (dr3, di3) = turned(pair(c, i)?, wc);
            let (dr4, di4) = turned(pair(d, i)?, wd);
            let (dr5, di5) = turned(pair(e, i)?, we);
            let (dr2, di2, dr5, di5) = (dr2 + dr5, di2 + di5, di2 - di5, dr5 - dr2);
            let (dr3, di3, dr4, di4) = (dr3 + dr4, di3 + di4, di3 - di4, dr4 - dr3);
            *forward(u, i)? = [re + dr2 + dr3, im + di2 + di3];
            let tr2 = re + TR11 * dr2 + TR12 * dr3;
            let ti2 = im + TR11 * di2 + TR12 * di3;
            let tr3 = re + TR12 * dr2 + TR11 * dr3;
            let ti3 = im + TR12 * di2 + TR11 * di3;
            let (tr5, tr4) = (dr5 * TI11 + dr4 * TI12, dr5 * TI12 - dr4 * TI11);
            let (ti5, ti4) = (di5 * TI11 + di4 * TI12, di5 * TI12 - di4 * TI11);
            *forward(w, i)? = [tr2 + tr5, ti5 + ti2];
            *backward(v, i)? = [tr2 - tr5, ti5 - ti2];
            *forward(y, i)? = [tr3 + tr4, ti4 + ti3];
            *backward(x, i)? = [tr3 - tr4, ti4 - ti3];
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shifted_impulse_has_the_expected_phase_in_every_bin() {
        let mut data = [0.0; LENGTH];
        data[37] = 1.0;
        RealFft::default().run(&mut data, &mut [0.0; LENGTH]).unwrap();
        let [dc, pairs @ .., nyquist] = data;
        assert_eq!((dc, nyquist), (1.0, -1.0));
        for (i, &[re, im]) in pairs.as_chunks::<2>().0.iter().enumerate() {
            let angle = -TAU * 37.0 * (i as f64 + 1.0) / LENGTH as f64;
            assert!((re - angle.cos()).abs() < 1e-12 && (im - angle.sin()).abs() < 1e-12, "phase at pair {i}");
        }
    }
}
