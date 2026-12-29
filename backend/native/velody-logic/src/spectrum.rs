//! Real transforms shared by the speech and song classifiers. The radix order, magnitude and logarithm follow NumPy.

pub type Pair = [f64; 2];

// Even rows start with a real value followed by (real, imaginary) pairs. Odd rows run backwards.
pub fn pair(row: &[f64], bin: usize) -> Option<Pair> {
    row.split_first()?.1.as_chunks::<2>().0.get(bin).copied()
}

pub fn forward(row: &mut [f64], bin: usize) -> Option<&mut Pair> {
    row.split_first_mut()?.1.as_chunks_mut::<2>().0.get_mut(bin)
}

pub fn backward(row: &mut [f64], bin: usize) -> Option<&mut Pair> {
    row.split_last_mut()?.1.as_rchunks_mut::<2>().1.iter_mut().rev().nth(bin)
}

pub fn turned([re, im]: Pair, [wr, wi]: Pair) -> (f64, f64) {
    (wr * re + wi * im, wr * im - wi * re)
}

/// One pocketfft radix-four stage, with one twiddle per complex column and input pair.
pub fn radix4<const N: usize, const BLOCKS: usize>(cc: &[f64], ch: &mut [f64], wa: &[[Pair; 3]]) -> Option<()> {
    let length = N.checked_mul(BLOCKS)?.checked_mul(4)?;
    if length == 0 || cc.len() != length || ch.len() != length || wa.len() != N.checked_sub(1)?.div_euclid(2) {
        return None;
    }
    const HALF_ROOT: f64 = std::f64::consts::FRAC_1_SQRT_2;
    let [a, b, c, d] = cc.as_chunks::<N>().0.as_chunks::<BLOCKS>().0 else { return None };
    for (k, [u, v, w, x]) in ch.as_chunks_mut::<N>().0.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (a, b, c, d) = (a.get(k)?, b.get(k)?, c.get(k)?, d.get(k)?);
        let tr1 = d.first()? + b.first()?;
        *w.first_mut()? = d.first()? - b.first()?;
        let tr2 = a.first()? + c.first()?;
        *v.last_mut()? = a.first()? - c.first()?;
        *u.first_mut()? = tr2 + tr1;
        *x.last_mut()? = tr2 - tr1;
        if N.is_multiple_of(2) {
            let ti1 = -HALF_ROOT * (d.last()? + b.last()?);
            let tr1 = HALF_ROOT * (b.last()? - d.last()?);
            *u.last_mut()? = a.last()? + tr1;
            *w.last_mut()? = a.last()? - tr1;
            *x.first_mut()? = ti1 + c.last()?;
            *v.first_mut()? = ti1 - c.last()?;
        }
        for (i, &[wb, wc, wd]) in wa.iter().enumerate() {
            let [re, im] = pair(a, i)?;
            let (cr2, ci2) = turned(pair(b, i)?, wb);
            let (cr3, ci3) = turned(pair(c, i)?, wc);
            let (cr4, ci4) = turned(pair(d, i)?, wd);
            let (tr1, tr4) = (cr4 + cr2, cr4 - cr2);
            let (ti1, ti4) = (ci2 + ci4, ci2 - ci4);
            let (tr2, tr3) = (re + cr3, re - cr3);
            let (ti2, ti3) = (im + ci3, im - ci3);
            *forward(u, i)? = [tr2 + tr1, ti1 + ti2];
            *backward(x, i)? = [tr2 - tr1, ti1 - ti2];
            *forward(w, i)? = [tr3 + ti4, tr4 + ti3];
            *backward(v, i)? = [tr3 - ti4, tr4 - ti3];
        }
    }
    Some(())
}

/// The magnitude of a complex number as NumPy's SIMD loop takes it: not `hypot`, whose last bit is another at times.
pub fn magnitude(re: f32, im: f32) -> f32 {
    let (re, im) = (re.abs(), im.abs());
    let (large, small) = if re >= im { (re, im) } else { (im, re) };
    if large == 0.0 {
        return 0.0;
    }
    let ratio = small / large;
    ratio.mul_add(ratio, 1.0).sqrt() * large
}

/// NumPy's base-10 logarithm on this processor family (`__svml_log10f16` of Intel's short vector maths, BSD-3-Clause, as
/// shipped inside NumPy), for positive normal numbers: all that is asked here, for nothing is below 1e-10.
pub fn log10(x: f32) -> Option<f32> {
    const C3: [u32; 16] = [
        0xbdc9_ae9b,
        0xbda6_fcf4,
        0xbd8b_ac76,
        0xbd6b_ca30,
        0xbd48_a99b,
        0xbd2c_0a9f,
        0xbd14_80db,
        0xbd00_faf2,
        0xbe82_3aa9,
        0xbe65_6348,
        0xbe4a_fbb9,
        0xbe34_6895,
        0xbe20_ffff,
        0xbe10_3a0b,
        0xbe01_a91c,
        0xbde9_e84e,
    ];
    const C2: [u32; 16] = [
        0x3e13_d888,
        0x3e10_a87c,
        0x3e0b_95c3,
        0x3e05_7f0b,
        0x3dfd_e038,
        0x3df0_80d9,
        0x3de3_4c1e,
        0x3dd6_8333,
        0x3dac_6e8e,
        0x3dd5_4a51,
        0x3df3_0f40,
        0x3e04_235d,
        0x3e0b_7033,
        0x3e10_2c90,
        0x3e12_ebad,
        0x3e14_1ff8,
    ];
    const C1: [u32; 16] = [
        0xbe5e_5a9b,
        0xbe5e_2677,
        0xbe5d_83f5,
        0xbe5c_6016,
        0xbe5a_bd0b,
        0xbe58_a6fd,
        0xbe56_2e02,
        0xbe53_62f8,
        0xbe68_e27c,
        0xbe64_6747,
        0xbe61_9a73,
        0xbe5f_f05a,
        0xbe5f_0570,
        0xbe5e_92d0,
        0xbe5e_662b,
        0xbe5e_5c08,
    ];
    const C0: [u32; 16] = [
        0x3ede_5bd8,
        0x3ede_5b45,
        0x3ede_57d8,
        0x3ede_4eb1,
        0x3ede_3d37,
        0x3ede_2166,
        0x3edd_f9d9,
        0x3edd_c5bb,
        0x3ede_08ed,
        0x3ede_32e7,
        0x3ede_4967,
        0x3ede_5490,
        0x3ede_597f,
        0x3ede_5b50,
        0x3ede_5bca,
        0x3ede_5bd9,
    ];
    const LOG10_2: u32 = 0x3e9a_209b;
    let bits = x.to_bits();
    let mut exponent = (bits >> 23).cast_signed().saturating_sub(127);
    let mut mantissa = f32::from_bits(bits & 0x007f_ffff | 0x3f80_0000);
    if mantissa >= 1.5 {
        mantissa *= 0.5;
        exponent = exponent.saturating_add(1);
    }
    let row = (mantissa.to_bits() >> 19 & 15) as usize;
    let r = mantissa - 1.0;
    let table = |values: &[u32; 16]| values.get(row).copied().map(f32::from_bits);
    let poly = table(&C3)?.mul_add(r, table(&C2)?).mul_add(r, table(&C1)?).mul_add(r, table(&C0)?);
    Some(poly.mul_add(r, exponent as f32 * f32::from_bits(LOG10_2)))
}
