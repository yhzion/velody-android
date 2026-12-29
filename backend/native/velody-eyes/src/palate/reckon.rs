//! Real 512-point pocketfft in NumPy's order. A one-bit change in the input can change a quantized MAEST prediction.

use velody_logic::py::num::to_f32;
use velody_logic::spectrum::{Pair, pair, radix4, turned};

/// The length of one window.
pub(crate) const FFT: usize = 512;
pub(super) const BINS: usize = FFT.div_euclid(2) + 1;

// Bin zero and the Nyquist bin are real, so only the inner pairs need rotations.
pub(crate) struct Rfft {
    four_4: [[Pair; 3]; 1],
    four_16: [[Pair; 3]; 7],
    four_64: [[Pair; 3]; 31],
    two_256: [[Pair; 1]; 127],
}

fn angles<const C: usize, const B: usize>(table: &[Pair], stride: usize) -> Option<[[Pair; C]; B]> {
    let mut rows = [[[0.0; 2]; C]; B];
    for (bin, row) in (1_usize..).zip(&mut rows) {
        for (column, point) in (1_usize..).zip(row) {
            *point = *table.get(stride.checked_mul(bin)?.checked_mul(column)?)?;
        }
    }
    Some(rows)
}

fn bin(re: f64, im: f64) -> (f32, f32) {
    (to_f32(re), to_f32(im))
}

impl Rfft {
    pub(crate) fn new() -> Option<Self> {
        // For 512 points pocketfft composes two rotations, not one sin_cos of the full angle.
        // Their rounding matters when bins cancel. The largest index here is 3 * 2 * 31 = 186.
        let mut fine = [(0.0, 0.0); 32];
        for (i, pair) in (0_u32..).zip(&mut fine) {
            let (sin, cos) = (std::f64::consts::TAU * f64::from(i) / 512.0).sin_cos();
            *pair = (cos, sin);
        }
        // Multiples of pi/8, reflected from the first octant even at pi/4.
        let (s, c) = std::f64::consts::FRAC_PI_8.sin_cos();
        let (sin45, cos45) = std::f64::consts::FRAC_PI_4.sin_cos();
        let coarse = [(1.0, 0.0), (c, s), (sin45, cos45), (s, c), (0.0, 1.0), (-s, c)];

        let table = coarse.map(|(a, b)| fine.map(|(x, y)| [a * x - b * y, a * y + b * x]));
        let table = table.as_flattened();
        Some(Self { four_4: angles(table, 32)?, four_16: angles(table, 8)?, four_64: angles(table, 2)?, two_256: angles(table, 1)? })
    }

    /// Four radix-four stages in double precision, then a radix-two stage that produces complex64 directly.
    pub(crate) fn run(&self, window: &mut [f64; FFT], scratch: &mut [f64; FFT], out: &mut [(f32, f32); BINS]) -> Option<()> {
        radix4::<1, 128>(window, scratch, &[])?;
        radix4::<4, 32>(scratch, window, &self.four_4)?;
        radix4::<16, 8>(window, scratch, &self.four_16)?;
        radix4::<64, 2>(scratch, window, &self.four_64)?;
        let [even, odd] = window.as_chunks::<256>().0 else { return None };
        let [dc, between @ .., nyquist] = out;
        let (low, high) = between.split_at_mut_checked(self.two_256.len())?;
        let (middle, high) = high.split_first_mut()?;
        *dc = bin(even.first()? + odd.first()?, 0.0);
        *nyquist = bin(even.first()? - odd.first()?, 0.0);
        *middle = bin(*even.last()?, -*odd.last()?);
        for (i, ((left, right), &[turn])) in low.iter_mut().zip(high.iter_mut().rev()).zip(&self.two_256).enumerate() {
            let [re, im] = pair(even, i)?;
            let (x, y) = turned(pair(odd, i)?, turn);
            *left = bin(re + x, y + im);
            *right = bin(re - x, y - im);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::Rfft;
    use velody_logic::spectrum::{log10, magnitude};

    /// Bits that `numpy` 2.5.5 gave for these numbers.
    #[test]
    fn numbers_come_out_as_numpy_writes_them() {
        let window = std::array::from_fn(|at| f32::from(u16::try_from(at * 7 % 113).unwrap()) / 113.0 - 0.5);
        let mut out = [(0.0, 0.0); 257];
        Rfft::new().unwrap().run(&mut window.map(f64::from), &mut [0.0; 512], &mut out).unwrap();
        let seen: Vec<u32> = [0, 1, 7, 128, 255, 256].iter().flat_map(|&at| [out[at].0.to_bits(), out[at].1.to_bits()]).collect();
        assert_eq!(seen, NUMPY_RFFT);
        assert_eq!([out[1], out[7], out[128]].map(|(re, im)| magnitude(re, im).to_bits()), NUMPY_ABS);
        assert_eq!([1.0, 1.0e-3 + 1.0, 2.5, 3.0, 1234.5678, 9.9e7].map(|one| log10(one).unwrap().to_bits()), NUMPY_LOG10);
    }

    #[test]
    fn mirrored_impulses_at_a_sixteenth_turn_have_a_real_spectrum() {
        let mut window = [0.0; 512];
        window[32] = 1.0;
        window[512 - 32] = 1.0;
        let mut out = [(0.0, 0.0); 257];
        Rfft::new().unwrap().run(&mut window, &mut [0.0; 512], &mut out).unwrap();
        assert!(out.iter().all(|&(_, im)| im == 0.0));
    }

    const NUMPY_RFFT: [u32; 12] = [
        0xc056a7a8, 0x00000000, 0xbf86f355, 0xbdce33b0, 0xc017292f, 0xbda606f1, 0x3f921fb7, 0x3fede049, 0x3fb8acd8, 0x3f78acba, 0x3f921fb8,
        0x00000000,
    ];
    const NUMPY_ABS: [u32; 3] = [0x3f879082, 0x40173ff9, 0x400b9612];
    const NUMPY_LOG10: [u32; 6] = [0x00000000, 0x39e3979c, 0x3ecbbecc, 0x3ef4493e, 0x4045db62, 0x40ffdc3f];
}
